//! What a session has changed.
//!
//! An agent may be using Git at the same moment, so reading leaves the repository alone: Git works
//! with a copy of the index and writes new objects to a folder of ours. The ID of the tree it
//! writes there names exactly this state of the files.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use sente_core::api::{
    ApiError, Change, ChangeKind, ChangedFile, ChangedLines, Changes, Commit, ErrorCode, Since,
};
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

use crate::folders::Git;
use crate::now;

/// How many states of the files a session keeps, for clients that still show an older one.
const KEPT: usize = 4;

const COMMIT_LIMIT: &str = "--max-count=200";

/// About 60,000 lines, which the window still draws smoothly.
const PATCH_LIMIT: u64 = 4 * 1024 * 1024;

/// Someone else's large files may have to be read once.
const READ_LIMIT: Duration = Duration::from_secs(60);

/// A session's files, for looking at what changed.
pub struct WorkingTree<'a> {
    pub git: Git<'a>,
    pub root: PathBuf,
    /// See [`Record::start`](crate::storage::Record::start).
    pub start: Option<String>,
    pub shared: bool,
    /// For what Git writes.
    pub folder: PathBuf,
}

/// The state of the files at one moment, and what to compare it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The folder with its objects. A higher number is newer.
    number: u64,
    start: String,
    last_commit: String,
    files: String,
}

impl fmt::Display for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            number,
            start,
            last_commit,
            files,
        } = self;
        write!(f, "{number}.{start}.{last_commit}.{files}")
    }
}

impl FromStr for Snapshot {
    type Err = anyhow::Error;

    /// The IDs become arguments of Git, so nothing else may pass.
    fn from_str(text: &str) -> Result<Self> {
        let parts: Vec<_> = text.split('.').collect();
        let [number, ids @ ..] = &parts[..] else {
            unreachable!("splitting always gives one part");
        };
        let is_id = |id: &&str| !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit());
        ensure!(
            ids.len() == 3 && ids.iter().all(is_id),
            "this is not a snapshot"
        );
        Ok(Self {
            number: number.parse().context("this is not a snapshot")?,
            start: ids[0].to_owned(),
            last_commit: ids[1].to_owned(),
            files: ids[2].to_owned(),
        })
    }
}

impl Snapshot {
    fn is_same_state(&self, other: &Self) -> bool {
        let number = self.number;
        *self
            == Self {
                number,
                ..other.clone()
            }
    }

    /// Whether nothing was committed in between.
    pub fn has_same_commit(&self, other: &Self) -> bool {
        self.last_commit == other.last_commit
    }

    fn before(&self, since: Since) -> &str {
        match since {
            Since::Start => &self.start,
            Since::LastCommit => &self.last_commit,
        }
    }
}

impl WorkingTree<'_> {
    pub async fn list(&self) -> Result<Changes, ApiError> {
        let (snapshot, problems) = self.take_snapshot().await?;
        let snapshot = self.name(snapshot)?;
        let (branch, commits, since_start, uncommitted) = tokio::try_join!(
            self.branch(),
            self.commits(&snapshot),
            self.files(&snapshot, Since::Start),
            self.files(&snapshot, Since::LastCommit),
        )?;
        self.forget_old_snapshots();
        Ok(Changes {
            snapshot: snapshot.to_string(),
            branch,
            shared: self.shared,
            commits,
            since_start,
            uncommitted,
            problems,
        })
    }

    pub async fn show(
        &self,
        snapshot: &Snapshot,
        since: Since,
        path: &str,
    ) -> Result<Change, ApiError> {
        self.check_known(snapshot)?;
        let files = self.files(snapshot, since).await?;
        let file = files.into_iter().find(|file| file.path == path);
        let file = file.with_context(|| format!("{path} has not changed"))?;
        let mut paths = vec![path];
        if let ChangeKind::Renamed { from } = &file.kind {
            paths.push(from);
        }
        if file.lines.is_none() {
            return Ok(Change::Binary {
                before: self.size(snapshot, snapshot.before(since), &paths).await?,
                after: self.size(snapshot, &snapshot.files, &paths[..1]).await?,
            });
        }
        Ok(match self.patch(snapshot, since, &paths).await? {
            Some(patch) => Change::Text { patch },
            None => Change::TooLarge,
        })
    }

    pub async fn branch(&self) -> Result<Option<String>> {
        let branch = ["symbolic-ref", "--quiet", "--short", "HEAD"];
        Ok(self.git.run(&self.root, &branch).await.ok())
    }

    /// Fails if the client saw this state too long ago.
    pub fn check_known(&self, snapshot: &Snapshot) -> Result<(), ApiError> {
        if self.objects(snapshot.number).is_dir() {
            return Ok(());
        }
        let message = "The files may have changed since. Look at the changes again.";
        Err(ApiError::new(ErrorCode::ChangedSince, message))
    }

    /// Also returns what Git could not read.
    pub async fn take_snapshot(&self) -> Result<(Snapshot, Vec<String>), ApiError> {
        let places = [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "index",
            "--git-path",
            "objects",
        ];
        let Ok(places) = self.git.run(&self.root, &places).await else {
            let message = "This session does not work in a Git repository.";
            return Err(ApiError::new(ErrorCode::NoRepository, message));
        };
        let (index, objects) = places.split_once('\n').context("unexpected git output")?;

        let number = self.new_folder()?;
        let own_objects = self.objects(number);
        let own_index = own_objects.with_extension("index");
        if Path::new(index).exists() {
            std::fs::copy(index, &own_index).context("could not copy Git's index")?;
        }
        let mut variables = reading(&own_objects, objects.into());
        variables.push(("GIT_INDEX_FILE", own_index.clone().into()));

        // The user's hooks are for changes of their own index. There are none in this folder.
        let no_hooks = format!("core.hooksPath={}", own_objects.display());
        let add = [
            "-c",
            &no_hooks,
            "-c",
            "advice.addEmbeddedRepo=false",
            "add",
            "--all",
            "--ignore-errors",
        ];
        let mut add_files = self.git.command(&self.root, &variables);
        let output = timeout(READ_LIMIT, add_files.args(add).output()).await;
        let output = output
            .context("Git took too long to read the files")?
            .context("could not run git")?;
        let errors = String::from_utf8_lossy(&output.stderr);
        // With 1, it has added everything else.
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(anyhow!("git add failed: {}", errors.trim()).into());
        }
        let problems = match output.status.success() {
            true => Vec::new(),
            false => errors.lines().map(str::to_owned).collect(),
        };

        let files = self.read(&variables, &["write-tree"]).await?;
        std::fs::remove_file(&own_index).context("could not remove the copy of Git's index")?;
        let last_commit = self.git.start(&self.root).await?;
        let snapshot = Snapshot {
            number,
            start: self.start(&last_commit).await?,
            last_commit,
            files: files.trim_end().to_owned(),
        };
        Ok((snapshot, problems))
    }

    /// Returns the last snapshot instead if it is of the same state, so that clients can tell, and
    /// looking often does not push out older ones.
    fn name(&self, snapshot: Snapshot) -> Result<Snapshot> {
        // Two clients can look at the same time.
        static NAMING: Mutex<()> = Mutex::new(());
        let _naming = NAMING.lock().unwrap();

        let state = |number| self.objects(number).with_extension("state");
        let read = |number| std::fs::read_to_string(state(number)).ok()?.parse().ok();
        let named = self.numbers().into_iter().filter_map(read);
        let last = named.max_by_key(|last: &Snapshot| last.number);
        if let Some(last) = last.filter(|last| last.is_same_state(&snapshot)) {
            self.forget(snapshot.number);
            return Ok(last);
        }
        std::fs::write(state(snapshot.number), snapshot.to_string())?;
        Ok(snapshot)
    }

    /// Files that differ between two states. Renamed ones count as deleted and added.
    pub async fn differing(&self, from: &Snapshot, to: &Snapshot) -> Result<Vec<String>> {
        let mut variables = self.variables(from).await?;
        // Each state has its own objects, and this compares two.
        if let Some((_, others)) = variables.last_mut() {
            let paths = [self.objects(to.number), PathBuf::from(&*others)];
            *others = std::env::join_paths(paths)?;
        }
        let compare = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        let args = [&compare[..], &[&from.files, &to.files]].concat();
        let names = self.read(&variables, &args).await?;
        Ok(names.split_terminator('\0').map(str::to_owned).collect())
    }

    /// Where the session's own changes begin. This moves on when the branch gets the newest
    /// commits of the default branch, because those are not the session's.
    async fn start(&self, head: &str) -> Result<String> {
        let started = match &self.start {
            Some(start) if self.is_tree(start).await => return Ok(start.clone()),
            Some(start) => self.merge_base(head, start).await,
            None => None,
        };
        let forked = match self.default_branch().await {
            Some(default) => self.merge_base(head, &default).await,
            None => None,
        };
        Ok(match (started, forked) {
            (Some(started), Some(forked))
                if self.merge_base(&started, &forked).await.as_ref() == Some(&started) =>
            {
                forked
            }
            (Some(start), _) | (None, Some(start)) => start,
            (None, None) => head.to_owned(),
        })
    }

    /// The default branch as this repository last saw it. Missing if it is the current one.
    async fn default_branch(&self) -> Option<String> {
        let branch = self.branch().await.ok()??;
        let remote = ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"];
        let known = self.git.run(&self.root, &remote).await.ok();
        let guesses = [
            "refs/remotes/origin/main",
            "refs/remotes/origin/master",
            "refs/heads/main",
            "refs/heads/master",
        ];
        for name in known.iter().map(String::as_str).chain(guesses) {
            let check = ["rev-parse", "--quiet", "--verify", name];
            if self.git.run(&self.root, &check).await.is_ok() {
                let short = name.rsplit_once("refs/heads/").map_or_else(
                    || name.trim_start_matches("refs/remotes/origin/"),
                    |(_, short)| short,
                );
                return (short != branch).then(|| name.to_owned());
            }
        }
        None
    }

    async fn is_tree(&self, id: &str) -> bool {
        let kind = self.git.run(&self.root, &["cat-file", "-t", id]).await;
        kind.is_ok_and(|kind| kind == "tree")
    }

    async fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        let args = ["merge-base", a, b];
        self.git.run(&self.root, &args).await.ok()
    }

    async fn commits(&self, snapshot: &Snapshot) -> Result<Vec<Commit>> {
        // Before the first commit, both are an empty tree.
        if self.is_tree(&snapshot.last_commit).await {
            return Ok(Vec::new());
        }
        let range = match self.is_tree(&snapshot.start).await {
            true => snapshot.last_commit.clone(),
            false => format!("{}..{}", snapshot.start, snapshot.last_commit),
        };
        let format = "--format=%H%x00%ct%x00%s";
        let log = ["log", COMMIT_LIMIT, "-z", format, &range, "--"];
        let log = self.read(&[], &log).await?;
        let mut parts = log.split_terminator('\0');
        let mut commits = Vec::new();
        while let Some(id) = parts.next() {
            commits.push(Commit {
                id: id.to_owned(),
                at: parts.next().context("a commit without a time")?.parse()?,
                title: parts.next().unwrap_or_default().to_owned(),
            });
        }
        Ok(commits)
    }

    pub async fn files(&self, snapshot: &Snapshot, since: Since) -> Result<Vec<ChangedFile>> {
        let variables = self.variables(snapshot).await?;
        let compare = [
            "diff-tree",
            "-r",
            "-z",
            "--find-renames",
            "--raw",
            "--numstat",
        ];
        let trees = [snapshot.before(since), &snapshot.files];
        let output = self
            .read(&variables, &[&compare[..], &trees].concat())
            .await?;
        changed_files(&output)
    }

    /// Returns `None` if the patch is too large.
    async fn patch(
        &self,
        snapshot: &Snapshot,
        since: Since,
        paths: &[&str],
    ) -> Result<Option<String>> {
        let compare = [
            "--literal-pathspecs",
            "diff-tree",
            "-r",
            "--patch",
            "--find-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            snapshot.before(since),
            &snapshot.files,
            "--",
        ];
        let mut command = self
            .git
            .command(&self.root, &self.variables(snapshot).await?);
        command
            .args(compare)
            .args(paths)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().context("could not run git")?;
        let output = child.stdout.take().context("git has no output")?;
        let mut patch = Vec::new();
        let reading = async {
            output.take(PATCH_LIMIT + 1).read_to_end(&mut patch).await?;
            if patch.len() as u64 > PATCH_LIMIT {
                return Ok(None);
            }
            let status = child.wait().await?;
            ensure!(status.success(), "git diff-tree failed");
            let patch = String::from_utf8_lossy(&patch);
            // Everything before the first change repeats the names.
            let start = patch.find("\n@@ ").map_or(patch.len(), |at| at + 1);
            Ok(Some(patch[start..].to_owned()))
        };
        timeout(READ_LIMIT, reading)
            .await
            .context("Git took too long to compare the files")?
    }

    /// The size of the first of these files that exists in `tree`.
    async fn size(&self, snapshot: &Snapshot, tree: &str, paths: &[&str]) -> Result<Option<u64>> {
        let variables = self.variables(snapshot).await?;
        let list = ["--literal-pathspecs", "ls-tree", "--long", "-z", tree, "--"];
        let entries = self.read(&variables, &[&list[..], paths].concat()).await?;
        // The mode, the type, the ID and the size come before a tab and the name.
        Ok(entries
            .split_once('\t')
            .and_then(|(entry, _)| entry.split_whitespace().last()?.parse().ok()))
    }

    async fn read(&self, variables: &[(&str, OsString)], args: &[&str]) -> Result<String> {
        let mut command = self.git.command(&self.root, variables);
        let output = timeout(READ_LIMIT, command.args(args).output()).await;
        let output = output
            .context("Git took too long to read the changes")?
            .context("could not run git")?;
        ensure!(
            output.status.success(),
            "Git could not read the changes: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Lets Git see a snapshot's own objects.
    async fn variables(&self, snapshot: &Snapshot) -> Result<Vec<(&'static str, OsString)>> {
        let objects = [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ];
        let objects = self.git.run(&self.root, &objects).await?;
        Ok(reading(&self.objects(snapshot.number), objects.into()))
    }

    fn objects(&self, number: u64) -> PathBuf {
        self.folder.join(number.to_string())
    }

    /// Two clients can ask at the same moment.
    fn new_folder(&self) -> Result<u64> {
        std::fs::create_dir_all(&self.folder)?;
        let mut number = now().unsigned_abs();
        while let Err(error) = std::fs::create_dir(self.objects(number)) {
            let is_taken = error.kind() == std::io::ErrorKind::AlreadyExists;
            ensure!(is_taken, "could not create a folder: {error}");
            number += 1;
        }
        Ok(number)
    }

    fn numbers(&self) -> Vec<u64> {
        let Ok(entries) = std::fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .collect()
    }

    fn forget_old_snapshots(&self) {
        let mut numbers = self.numbers();
        numbers.sort_unstable();
        numbers.truncate(numbers.len().saturating_sub(KEPT));
        for number in numbers {
            self.forget(number);
        }
    }

    fn forget(&self, number: u64) {
        let objects = self.objects(number);
        for extension in ["index", "state"] {
            std::fs::remove_file(objects.with_extension(extension)).ok();
        }
        std::fs::remove_dir_all(objects).ok();
    }
}

fn reading(own_objects: &Path, objects: OsString) -> Vec<(&'static str, OsString)> {
    vec![
        ("GIT_OPTIONAL_LOCKS", "0".into()),
        ("GIT_OBJECT_DIRECTORY", own_objects.into()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects),
    ]
}

/// Reads what `git diff-tree --raw --numstat -z` prints: first every file with how it changed, then
/// every file again with its number of lines.
fn changed_files(output: &str) -> Result<Vec<ChangedFile>> {
    let mut parts = output.split_terminator('\0').peekable();
    let mut files = Vec::new();
    while let Some(raw) = parts.next_if(|part| part.starts_with(':')) {
        let mut name = || Ok::<_, anyhow::Error>(parts.next().context("no name")?.to_owned());
        let status = raw.rsplit_once(' ').context("no status")?.1;
        let (kind, path) = match status.as_bytes().first() {
            Some(b'A') => (ChangeKind::Added, name()?),
            Some(b'D') => (ChangeKind::Deleted, name()?),
            Some(b'R') => (ChangeKind::Renamed { from: name()? }, name()?),
            _ => (ChangeKind::Changed, name()?),
        };
        files.push(ChangedFile {
            path,
            kind,
            lines: None,
        });
    }
    for file in &mut files {
        let counts = parts.next().context("no number of lines")?;
        let mut counts = counts.splitn(3, '\t');
        let mut count = || counts.next().and_then(|count| count.parse().ok());
        file.lines = match (count(), count()) {
            (Some(added), Some(removed)) => Some(ChangedLines { added, removed }),
            _ => None,
        };
        if let ChangeKind::Renamed { .. } = file.kind {
            parts.nth(1);
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_can_only_name_numbers_and_ids() {
        let text = "17.4b825dc6.aa.0f";
        let snapshot: Snapshot = text.parse().unwrap();
        assert_eq!(snapshot.to_string(), text);
        for wrong in [
            "",
            "17",
            "17.aa.bb",
            "17.aa.bb.",
            "../x.aa.bb.cc",
            "17.aa.bb.cc.dd",
            "17.aa.--output=x.cc",
            "17.aa.HEAD.cc",
        ] {
            assert!(wrong.parse::<Snapshot>().is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn names_can_contain_anything() {
        let output = ":100644 100644 1 2 M\0a\tb\nc\0:100644 100644 1 1 R087\0old\0:new\0\
                      :000000 100644 0 3 A\0pic.png\0\
                      3\t1\ta\tb\nc\x000\t2\t\0old\0:new\0-\t-\tpic.png\0";
        let lines = |added, removed| Some(ChangedLines { added, removed });
        let file = |path: &str, kind, lines| ChangedFile {
            path: path.to_owned(),
            kind,
            lines,
        };
        let from = "old".to_owned();
        assert_eq!(
            changed_files(output).unwrap(),
            [
                file("a\tb\nc", ChangeKind::Changed, lines(3, 1)),
                file(":new", ChangeKind::Renamed { from }, lines(0, 2)),
                file("pic.png", ChangeKind::Added, None),
            ]
        );
        assert_eq!(changed_files("").unwrap(), []);
    }
}
