//! From a session's changed files to a pull request.

use std::fmt::Write as _;
use std::io::Write as _;

use anyhow::{Context, Result, bail, ensure};
use sente_core::api::{
    Change, ChangeKind, ChangedFile, Changes, NewPullRequest, PullRequests, Remote, Reply, Request,
    SessionInfo, Since, Unpushed,
};
use sente_daemon::client::Client;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::sessions::short;

const SHORT_COMMIT: usize = 8;

pub async fn show(client: &mut Client, session: &SessionInfo) -> Result<()> {
    let changes = list(client, session).await?;
    print!("{}", describe(session, &changes));
    Ok(())
}

/// Shows what changed in one file since the session started.
pub async fn show_file(client: &mut Client, session: &SessionInfo, path: String) -> Result<()> {
    let snapshot = list(client, session).await?.snapshot;
    let show = Request::ShowChange {
        session: session.id.clone(),
        snapshot,
        since: Since::Start,
        path,
    };
    let Reply::Change(change) = request(client, show).await? else {
        bail!("unexpected answer from the daemon");
    };
    match change {
        Change::Text { patch } if patch.is_empty() => println!("The content is the same."),
        Change::Text { patch } => print!("{}", visible(&patch)),
        Change::Binary { before, after } => {
            let size = |size: Option<u64>| match size {
                Some(size) => format!("{size} bytes"),
                None => "no file".to_owned(),
            };
            println!("Not text. Before: {}. Now: {}.", size(before), size(after));
        }
        Change::TooLarge => println!("This change is too large to show."),
    }
    Ok(())
}

pub async fn commit(
    client: &mut Client,
    session: &SessionInfo,
    message: Option<String>,
    leave_out: &[String],
) -> Result<()> {
    let changes = list(client, session).await?;
    for path in leave_out {
        let is_known = changes.uncommitted.iter().any(|file| file.path == *path);
        ensure!(is_known, "{path} has no changes to leave out.");
    }
    let files = changes.uncommitted.iter();
    let files: Vec<_> = files
        .filter(|file| !leave_out.contains(&file.path))
        .collect();
    ensure!(!files.is_empty(), "There is nothing to commit.");
    let message = message
        .or_else(|| session.title.clone())
        .context("This session has no title yet, so add --message.")?;
    let commit = Request::Commit {
        session: session.id.clone(),
        snapshot: changes.snapshot,
        message,
        paths: files.iter().map(|file| file.path.clone()).collect(),
    };
    let Reply::Changes(after) = request(client, commit).await? else {
        bail!("unexpected answer from the daemon");
    };
    let mut text = String::new();
    if let Some(commit) = after.commits.first() {
        let id = commit.id.get(..SHORT_COMMIT).unwrap_or(&commit.id);
        writeln!(text, "Committed {id}: {}", visible(&commit.title))?;
    }
    add_files(&mut text, files);
    print!("{text}");
    Ok(())
}

pub async fn push(client: &mut Client, session: &SessionInfo) -> Result<()> {
    let id = session.id.clone();
    let remote = remote(client, Request::Push { session: id }).await?;
    println!("Pushed {} to {}", remote.branch, remote.address);
    match remote.pull_requests {
        PullRequests::Available { open: None, .. } => {
            let id = short(&session.id);
            println!("To open a pull request: sente pull-request {id}");
        }
        PullRequests::Available {
            open: Some(open), ..
        } => println!("Its pull request: {}", open.url),
        PullRequests::Unavailable { .. } => {}
    }
    Ok(())
}

/// What the user can choose about a pull request. The rest has a default.
pub struct PullRequestOptions {
    pub title: Option<String>,
    pub body: Option<String>,
    pub draft: bool,
    /// The user has said yes already.
    pub yes: bool,
}

pub async fn open_pull_request(
    client: &mut Client,
    session: &SessionInfo,
    options: PullRequestOptions,
) -> Result<()> {
    let id = session.id.clone();
    let remote = remote(client, Request::InspectRemote { session: id }).await?;
    if let Some(refusal) = remote.refusal {
        bail!(refusal);
    }
    let (repository, open) = match remote.pull_requests {
        PullRequests::Available { repository, open } => (repository, open),
        PullRequests::Unavailable { reason } => bail!(reason),
    };
    if let Some(open) = open {
        println!("This branch already has a pull request: {}", open.url);
        return Ok(());
    }
    if remote.unpushed != Unpushed::Nothing {
        let id = short(&session.id);
        bail!(
            "{} has commits to push first: sente push {id}",
            remote.branch
        );
    }
    let changes = list(client, session).await?;
    let new = NewPullRequest {
        title: options
            .title
            .or_else(|| default_title(session.title.as_deref(), &changes))
            .context("This session has no title yet, so add --title.")?,
        body: options.body.unwrap_or_else(|| list_commits(&changes)),
        draft: options.draft,
        repository,
        into: remote
            .default_branch
            .context("the default branch is unknown")?,
    };
    let kind = if new.draft {
        "draft pull request"
    } else {
        "pull request"
    };
    println!("A {kind} in {}:", new.repository);
    println!("  {} -> {}", remote.branch, new.into);
    println!("  Title: {}", visible(&new.title));
    for line in visible(&new.body).lines() {
        println!("  {line}");
    }
    if !changes.uncommitted.is_empty() {
        let count = changes.uncommitted.len();
        println!("Not in it, because they are not committed: {count} changed files.");
    }
    if !options.yes && !confirm("Open it? [y/N] ").await? {
        println!("Nothing was opened.");
        return Ok(());
    }
    let open = Request::OpenPullRequest {
        session: session.id.clone(),
        new,
    };
    let Reply::PullRequest(opened) = request(client, open).await? else {
        bail!("unexpected answer from the daemon");
    };
    println!("Opened {}", opened.url);
    Ok(())
}

async fn confirm(question: &str) -> Result<bool> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    BufReader::new(tokio::io::stdin())
        .read_line(&mut answer)
        .await?;
    Ok(answer.trim().eq_ignore_ascii_case("y"))
}

async fn list(client: &mut Client, session: &SessionInfo) -> Result<Changes> {
    let session = session.id.clone();
    match request(client, Request::ListChanges { session }).await? {
        Reply::Changes(changes) => Ok(changes),
        _ => bail!("unexpected answer from the daemon"),
    }
}

async fn remote(client: &mut Client, asked: Request) -> Result<Remote> {
    match request(client, asked).await? {
        Reply::Remote(remote) => Ok(remote),
        _ => bail!("unexpected answer from the daemon"),
    }
}

async fn request(client: &mut Client, request: Request) -> Result<Reply> {
    match client.request(request).await? {
        Ok(reply) => Ok(reply),
        Err(error) => bail!(error.message),
    }
}

/// The title of a pull request. The title of a session can be cut off, so a commit's is better.
fn default_title(session: Option<&str>, changes: &Changes) -> Option<String> {
    match &changes.commits[..] {
        [only] => Some(only.title.clone()),
        _ => session.map(str::to_owned),
    }
}

/// The text of a pull request with several commits. The title of a single one is the title already.
fn list_commits(changes: &Changes) -> String {
    if changes.commits.len() < 2 {
        return String::new();
    }
    let commits = changes.commits.iter().rev();
    let lines: Vec<_> = commits
        .map(|commit| format!("- {}", commit.title))
        .collect();
    lines.join("\n")
}

fn describe(session: &SessionInfo, changes: &Changes) -> String {
    let mut text = format!("In {}", session.folder.path.display());
    if let Some(branch) = &changes.branch {
        text += &format!(", on the branch {branch}");
    }
    text += ".\n";
    if changes.shared {
        text += "This folder is not only for this session, so changes by others are included.\n";
    }
    if !changes.commits.is_empty() {
        text += "\nCommits:\n";
        for commit in &changes.commits {
            let id = commit.id.get(..SHORT_COMMIT).unwrap_or(&commit.id);
            text += &format!("  {id}  {}\n", visible(&commit.title));
        }
        text += "\nChanged since the session started:\n";
        add_files(&mut text, &changes.since_start);
    }
    text += "\nNot committed:\n";
    add_files(&mut text, &changes.uncommitted);
    for problem in &changes.problems {
        text += &format!("Not included: {}\n", visible(problem));
    }
    text
}

fn add_files<'f>(text: &mut String, files: impl IntoIterator<Item = &'f ChangedFile>) {
    let before = text.len();
    for file in files {
        let (kind, from) = match &file.kind {
            ChangeKind::Added => ("new", None),
            ChangeKind::Changed => ("changed", None),
            ChangeKind::Deleted => ("deleted", None),
            ChangeKind::Renamed { from } => ("renamed", Some(from)),
        };
        let lines = match file.lines {
            Some(lines) => format!("+{} -{}", lines.added, lines.removed),
            None => "not text".to_owned(),
        };
        *text += &format!("  {kind:<8} {lines:>12}  {}", visible_line(&file.path));
        if let Some(from) = from {
            *text += &format!(" (was {})", visible_line(from));
        }
        *text += "\n";
    }
    if text.len() == before {
        *text += "  Nothing\n";
    }
}

/// Files and commits can contain anything, also commands for the terminal.
fn visible(text: &str) -> String {
    let show = |char: char| match char {
        '\n' | '\t' => char.to_string(),
        _ if char.is_control() => char.escape_default().to_string(),
        _ => char.to_string(),
    };
    text.chars().map(show).collect()
}

fn visible_line(text: &str) -> String {
    visible(text).replace('\n', "\\n").replace('\t', "\\t")
}

#[cfg(test)]
mod tests {
    use sente_core::api::{ChangedLines, Commit};

    use super::*;

    #[test]
    fn names_cannot_control_the_terminal() {
        let file = |path: &str, kind, lines| ChangedFile {
            path: path.to_owned(),
            kind,
            lines,
        };
        let from = "old\tname.txt".to_owned();
        let (added, removed) = (3, 12);
        let files = [
            file("a\x1b[2J\nb.txt", ChangeKind::Added, None),
            file(
                "é.txt",
                ChangeKind::Renamed { from },
                Some(ChangedLines { added, removed }),
            ),
        ];
        let mut text = String::new();
        add_files(&mut text, &files);
        let expected = "  new          not text  a\\u{1b}[2J\\nb.txt\n  \
                        renamed        +3 -12  é.txt (was old\\tname.txt)\n";
        assert_eq!(text, expected);
        assert_eq!(visible("+a\tb\r\n"), "+a\tb\\r\n");
    }

    #[test]
    fn a_pull_request_lists_its_commits_from_the_first() {
        let commit = |title: &str| Commit {
            id: "1".to_owned(),
            title: title.to_owned(),
            at: 0,
        };
        let mut changes = Changes {
            snapshot: String::new(),
            branch: None,
            shared: false,
            commits: vec![commit("Second"), commit("First")],
            since_start: Vec::new(),
            uncommitted: Vec::new(),
            problems: Vec::new(),
        };
        assert_eq!(list_commits(&changes), "- First\n- Second");
        assert_eq!(default_title(Some("A…"), &changes).unwrap(), "A…");
        changes.commits.pop();
        assert_eq!(list_commits(&changes), "");
        assert_eq!(default_title(Some("A…"), &changes).unwrap(), "Second");
    }
}
