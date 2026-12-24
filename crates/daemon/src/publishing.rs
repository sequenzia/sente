//! Commits a session's changes, pushes its branch and opens a pull request, each only when the user
//! asks for it.
//!
//! All of it uses the user's own `git` and `gh`, so Sente never sees a login. It never pushes to the
//! default branch, never forces anything and never merges.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use sente_core::api::{
    ApiError, ChangeKind, Changes, ErrorCode, NewPullRequest, PullRequest, PullRequests, Remote,
    Since, Unpushed,
};
use sente_core::environment::{Environment, Login};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::process::Command;

use crate::changes::{Snapshot, WorkingTree};
use crate::programs::{HOOK_LIMIT, finish};

const SERVER_LIMIT: Duration = Duration::from_secs(60);

/// What a hook prints can be long, and the reason is usually at the end.
const MESSAGE_LIMIT: usize = 4000;

/// Without a terminal, nobody could answer.
const NO_QUESTIONS: [(&str, &str); 4] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
    ("GH_PROMPT_DISABLED", "1"),
];

/// Where a branch goes, as the server itself says.
struct Target {
    remote: String,
    /// As Git uses it. It can contain a password.
    url: String,
    branch: String,
    default_branch: Option<String>,
    unpushed: Unpushed,
}

impl Target {
    fn address(&self) -> String {
        without_login(&self.url)
    }

    /// Why this branch cannot be pushed, if so.
    fn refusal(&self) -> Option<String> {
        let Self {
            branch,
            default_branch,
            ..
        } = self;
        match default_branch {
            None => Some(
                "The server does not say what its default branch is, and Sente never pushes to \
                 that one."
                    .to_owned(),
            ),
            Some(default) if default == branch => Some(format!(
                "{branch} is the default branch, and Sente never pushes to that one. Create \
                 another branch first."
            )),
            Some(_) if self.unpushed == Unpushed::Diverged => Some(format!(
                "On the server, {branch} has commits that are missing here. Get them first."
            )),
            Some(_) if self.unpushed == (Unpushed::NewBranch { commits: 0 }) => Some(format!(
                "The server already has every commit of {branch}, so there is nothing to push yet."
            )),
            Some(_) => None,
        }
    }
}

impl WorkingTree<'_> {
    /// Commits exactly these files, as they were in the snapshot. If this fails, for example because
    /// of a hook, Git's index is as it was before.
    pub async fn commit(
        &self,
        snapshot: &Snapshot,
        message: &str,
        paths: &[String],
    ) -> Result<Changes, ApiError> {
        if message.trim().is_empty() {
            return Err(failed("A commit needs a message."));
        }
        if paths.is_empty() {
            return Err(failed("Choose at least one file."));
        }
        self.check_known(snapshot)?;
        let files = self.files(snapshot, Since::LastCommit).await?;
        let mut chosen = Vec::new();
        for path in paths {
            let file = files.iter().find(|file| file.path == *path);
            let file = file.with_context(|| format!("{path} has no changes to commit"))?;
            chosen.push(path.as_str());
            if let ChangeKind::Renamed { from } = &file.kind {
                chosen.push(from);
            }
        }

        let (current, _) = self.take_snapshot().await?;
        let differing: HashSet<_> = self
            .differing(snapshot, &current)
            .await?
            .into_iter()
            .collect();
        let changed: Vec<_> = chosen
            .iter()
            .filter(|path| differing.contains(**path))
            .copied()
            .collect();
        if !changed.is_empty() || !snapshot.has_same_commit(&current) {
            let what = match changed.is_empty() {
                true => "There is a new commit".to_owned(),
                false => format!("{} changed", changed.join(", ")),
            };
            let message = format!("{what} since you looked at the changes. Look at them again.");
            return Err(ApiError::new(ErrorCode::ChangedSince, message));
        }

        // Git commits a chosen file only if it knows it.
        let new = self.unknown_files(&chosen).await?;
        self.with_paths(&["add", "--intent-to-add"], &new).await?;
        let commit = ["commit", "--quiet", "--only", "--message", message];
        if let Err(error) = self.with_paths(&commit, &chosen).await {
            self.with_paths(&["reset", "--quiet"], &new).await?;
            return Err(error.into());
        }
        self.list().await
    }

    /// Asks the server about the branch, and `gh` about its pull requests.
    pub async fn inspect_remote(&self) -> Result<Remote, ApiError> {
        let target = self.target().await?;
        let pull_requests = match self.pull_requests(&target).await {
            Ok((_, pull_requests)) => pull_requests,
            Err(error) => PullRequests::Unavailable {
                reason: format!("{error:#}"),
            },
        };
        Ok(Remote {
            address: target.address(),
            refusal: target.refusal(),
            branch: target.branch,
            default_branch: target.default_branch,
            unpushed: target.unpushed,
            pull_requests,
        })
    }

    pub async fn push(&self) -> Result<Remote, ApiError> {
        let target = self.target().await?;
        if let Some(refusal) = target.refusal() {
            return Err(failed(refusal));
        }
        // Naming both sides keeps other settings from choosing another branch.
        let branch = format!("refs/heads/{0}:refs/heads/{0}", target.branch);
        let push = [
            "push",
            "--quiet",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--set-upstream",
            &target.remote,
            &branch,
        ];
        self.ask_server(&push, HOOK_LIMIT)
            .await
            .map_err(|error| failed(hide_login(&format!("{error:#}"), &target.url)))?;
        self.inspect_remote().await
    }

    pub async fn open_pull_request(&self, new: &NewPullRequest) -> Result<PullRequest, ApiError> {
        if new.title.trim().is_empty() {
            return Err(failed("A pull request needs a title."));
        }
        let target = self.target().await?;
        if let Some(refusal) = target.refusal() {
            return Err(failed(refusal));
        }
        if target.unpushed != Unpushed::Nothing {
            let message = format!("{} has commits that are not pushed yet.", target.branch);
            return Err(failed(message));
        }
        let (address, pull_requests) = self.pull_requests(&target).await?;
        let PullRequests::Available { repository, open } = pull_requests else {
            return Err(failed("Pull requests are not available here."));
        };
        if let Some(open) = open {
            let message = format!("This branch already has a pull request: {}", open.url);
            return Err(failed(message));
        }
        if repository != new.repository || target.default_branch.as_ref() != Some(&new.into) {
            let message = "The pull request would go somewhere else now. Look at it again.";
            return Err(ApiError::new(ErrorCode::ChangedSince, message));
        }
        let mut create = vec![
            "pr".to_owned(),
            "create".to_owned(),
            format!("--repo={address}"),
            format!("--head={}", target.branch),
            format!("--base={}", new.into),
            format!("--title={}", new.title),
            format!("--body={}", new.body),
        ];
        if new.draft {
            create.push("--draft".to_owned());
        }
        let output = self.gh(&create).await?;
        let url = output.lines().last().unwrap_or_default().trim();
        let number = url.rsplit('/').next().and_then(|part| part.parse().ok());
        Ok(PullRequest {
            number: number.with_context(|| format!("unexpected answer from gh: {output}"))?,
            url: url.to_owned(),
            title: new.title.clone(),
            draft: new.draft,
        })
    }

    async fn target(&self) -> Result<Target, ApiError> {
        let Some(branch) = self.branch().await? else {
            return Err(failed("No branch is checked out here."));
        };
        let remote = self.remote_of(&branch).await?;
        let addresses = ["remote", "get-url", "--push", "--all", &remote];
        let addresses = self.git.run(&self.root, &addresses).await?;
        let mut addresses = addresses.lines();
        let (Some(url), None) = (addresses.next(), addresses.next()) else {
            let message = format!("{remote} has more than one address to push to.");
            return Err(failed(message));
        };
        let on_server = format!("refs/heads/{branch}");
        let list = ["ls-remote", "--symref", "--", url, "HEAD", &on_server];
        let list = self.ask_server(&list, SERVER_LIMIT).await;
        let list = list.map_err(|error| failed(hide_login(&format!("{error:#}"), url)))?;
        let on_server = list
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == on_server)
            .map(|(id, _)| id);
        Ok(Target {
            unpushed: self.unpushed(&remote, on_server).await?,
            default_branch: list
                .lines()
                .find_map(|line| {
                    line.strip_prefix("ref: refs/heads/")?
                        .strip_suffix("\tHEAD")
                })
                .map(str::to_owned),
            url: url.to_owned(),
            remote,
            branch,
        })
    }

    /// The remote that `git push` would use.
    async fn remote_of(&self, branch: &str) -> Result<String, ApiError> {
        let settings = [
            format!("branch.{branch}.pushRemote"),
            "remote.pushDefault".to_owned(),
            format!("branch.{branch}.remote"),
        ];
        let remotes = self.git.run(&self.root, &["remote"]).await?;
        let mut remotes = remotes.lines().peekable();
        if remotes.peek().is_none() {
            return Err(failed("This repository has no remote to push to."));
        }
        let remotes: Vec<_> = remotes.collect();
        for setting in &settings {
            let chosen = self
                .git
                .run(&self.root, &["config", "--get", setting])
                .await;
            if let Ok(chosen) = chosen
                && remotes.contains(&&*chosen)
            {
                return Ok(chosen);
            }
        }
        match remotes[..] {
            [only] => Ok(only.to_owned()),
            _ if remotes.contains(&"origin") => Ok("origin".to_owned()),
            _ => Err(failed(
                "This repository has several remotes, and none of them is the one to push to.",
            )),
        }
    }

    async fn unpushed(&self, remote: &str, on_server: Option<&str>) -> Result<Unpushed> {
        let head = self.git.start(&self.root).await?;
        let count = async |range: &[&str]| -> Result<u32> {
            let count = [&["rev-list", "--count"], range].concat();
            Ok(self.git.run(&self.root, &count).await?.parse()?)
        };
        let Some(on_server) = on_server else {
            let known = format!("--remotes={remote}");
            let commits = count(&["HEAD", "--not", &known]).await?;
            return Ok(Unpushed::NewBranch { commits });
        };
        if on_server == head {
            return Ok(Unpushed::Nothing);
        }
        let check = ["merge-base", "--is-ancestor", on_server, "HEAD"];
        if self.git.run(&self.root, &check).await.is_err() {
            return Ok(Unpushed::Diverged);
        }
        let commits = count(&[&format!("{on_server}..HEAD")]).await?;
        Ok(Unpushed::Commits { commits })
    }

    /// Also returns the repository's address, which is safe to show.
    async fn pull_requests(&self, target: &Target) -> Result<(String, PullRequests)> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Repository {
            name_with_owner: String,
            url: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Open {
            number: u64,
            url: String,
            title: String,
            is_draft: bool,
            is_cross_repository: bool,
        }

        let view = [
            "repo",
            "view",
            &target.address(),
            "--json=nameWithOwner,url",
        ];
        let repository = self.gh_json::<Repository>(&view).await;
        let repository =
            repository.with_context(|| format!("No pull requests for {}", target.address()))?;
        let list = [
            "pr",
            "list",
            "--state=open",
            &format!("--repo={}", repository.url),
            &format!("--head={}", target.branch),
            "--json=number,url,title,isDraft,isCrossRepository",
        ];
        let open: Vec<Open> = self.gh_json(&list).await?;
        // Someone else's copy of the repository can have a branch with the same name.
        let open = open.into_iter().find(|open| !open.is_cross_repository);
        let pull_requests = PullRequests::Available {
            repository: repository.name_with_owner,
            open: open.map(|open| PullRequest {
                number: open.number,
                url: open.url,
                title: open.title,
                draft: open.is_draft,
            }),
        };
        Ok((repository.url, pull_requests))
    }

    async fn gh_json<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T> {
        serde_json::from_str(&self.gh(args).await?).context("unexpected answer from gh")
    }

    async fn gh(&self, args: &[impl AsRef<str>]) -> Result<String> {
        let environment: &Environment = self.git.0;
        let program = environment.find("gh").context(
            "Pull requests need GitHub's command-line tool. Install it from https://cli.github.com",
        )?;
        let mut command = Command::new(program);
        command
            .args(args.iter().map(AsRef::as_ref))
            .current_dir(&self.root)
            .envs(NO_QUESTIONS)
            .env("NO_COLOR", "1");
        environment.apply(&mut command, Login::AgentDefault);
        run(command, SERVER_LIMIT, &[]).await
    }

    async fn ask_server(&self, args: &[&str], limit: Duration) -> Result<String> {
        let variables = NO_QUESTIONS.map(|(name, value)| (name, value.into()));
        let mut command = self.git.command(&self.root, &variables);
        command
            .args(["-c", "credential.interactive=false"])
            .args(args);
        run(command, limit, &[]).await
    }

    /// Runs Git with files that can have any name, and any number of them.
    async fn with_paths(&self, args: &[&str], paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut command = self.git.command(&self.root, &[]);
        command
            .arg("--literal-pathspecs")
            .args(args)
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(command, HOOK_LIMIT, paths.join("\0").as_bytes()).await?;
        Ok(())
    }

    /// The files that are not in Git's index.
    async fn unknown_files<'p>(&self, paths: &[&'p str]) -> Result<Vec<&'p str>> {
        let mut command = self.git.command(&self.root, &[]);
        command.args(["ls-files", "-z"]);
        let known = run(command, SERVER_LIMIT, &[]).await?;
        let known: HashSet<_> = known.split_terminator('\0').collect();
        let is_unknown = |path: &&str| !known.contains(path) && self.root.join(path).exists();
        Ok(paths.iter().copied().filter(is_unknown).collect())
    }
}

/// Runs a program and returns what it printed. If it fails, that is the error.
async fn run(mut command: Command, limit: Duration, input: &[u8]) -> Result<String> {
    // The daemon may end while a hook runs, and the commit should still be complete.
    command.kill_on_drop(false);
    let output = finish(command, limit, input).await?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    ensure!(
        output.status.success(),
        "{}",
        end_of(&format!("{}\n{}", stdout.trim(), stderr.trim()))
    );
    Ok(stdout.into_owned())
}

/// The last part of a long message, from the start of a line.
fn end_of(message: &str) -> &str {
    let message = message.trim();
    if message.is_empty() {
        return "It failed without a reason.";
    }
    let Some(start) = message.len().checked_sub(MESSAGE_LIMIT) else {
        return message;
    };
    let start = message.ceil_char_boundary(start);
    let line = message[start..]
        .find('\n')
        .map_or(start, |at| start + at + 1);
    &message[line..]
}

/// Leaves out the user name and password that a web address can contain.
fn without_login(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme @ ("http" | "https"), rest)) => {
            let host_end = rest.find('/').unwrap_or(rest.len());
            let host = rest[..host_end].rfind('@').map_or(0, |at| at + 1);
            format!("{scheme}://{}", &rest[host..])
        }
        _ => url.to_owned(),
    }
}

fn hide_login(message: &str, url: &str) -> String {
    message.replace(url, &without_login(url))
}

fn failed(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Failed, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_never_shows_a_login() {
        for (url, shown) in [
            (
                "https://me:secret@example.com/a/b.git",
                "https://example.com/a/b.git",
            ),
            ("https://token@example.com", "https://example.com"),
            ("https://example.com/a@b/c", "https://example.com/a@b/c"),
            ("git@example.com:a/b.git", "git@example.com:a/b.git"),
            ("/folder/far.git", "/folder/far.git"),
        ] {
            assert_eq!(without_login(url), shown);
        }
        let url = "https://me:secret@example.com/a";
        let message = format!("fatal: unable to access '{url}/': no network");
        assert!(!hide_login(&message, url).contains("secret"));
    }

    #[test]
    fn a_long_message_keeps_its_end() {
        let long = "é\n".repeat(5000) + "the reason";
        let end = end_of(&long);
        assert!(end.len() <= MESSAGE_LIMIT && end.starts_with('é') && end.ends_with("the reason"));
        assert_eq!(end_of(" short \n"), "short");
        assert!(!end_of("\n").is_empty());
    }
}
