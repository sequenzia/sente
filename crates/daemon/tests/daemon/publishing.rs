//! From changed files to a pull request. The server is a folder, and `gh` is a script, so that no
//! test can reach GitHub.

use sente_core::api::{
    ChangeKind, Changes, NewPullRequest, PullRequest, PullRequests, Remote, Unpushed,
};

use super::changes::{commit, file_names, in_worktree, stage, titles, write};
use super::*;

/// Answers like `gh`, and writes down what it was asked. `open` is what it says about open pull
/// requests, until it has created one.
const GH: &str = r#"#!/bin/sh
here="$(dirname "$0")"
for part in "$@"; do printf '%s\n' "$part" >> "$here/gh.log"; done
echo "--" >> "$here/gh.log"
case "$1 $2" in
    "repo view") echo '{"nameWithOwner":"me/far","url":"https://github.example/me/far"}' ;;
    "pr list") cat "$here/gh.open" ;;
    "pr create")
        sleep 0.3
        echo '[{"number":7,"url":"https://github.example/me/far/pull/7","title":"T","isDraft":false,"isCrossRepository":false}]' > "$here/gh.open"
        echo "Creating pull request"
        echo "https://github.example/me/far/pull/7" ;;
esac
"#;

impl World {
    fn add_gh(&self, open: &str) {
        let bin = self.folder.join("bin");
        write_script(&bin.join("gh"), GH);
        write(&bin, "gh.open", open);
    }

    /// What `gh` was asked, one list of arguments for each time.
    fn asked_gh(&self, first: &str) -> Vec<Vec<String>> {
        let log = lines(self.folder.join("bin/gh.log"));
        let calls = log.split(|line| line == "--").map(<[String]>::to_vec);
        calls
            .filter(|call| call.join(" ").starts_with(first))
            .collect()
    }

    /// A repository with a remote whose default branch is `default`.
    fn with_remote(&self, default: &str) -> (PathBuf, PathBuf) {
        let folder = self.repository("repo", "");
        set_author(&folder);
        let far = self.folder.join("far.git");
        std::fs::create_dir(&far).unwrap();
        let branch = format!("--initial-branch={default}");
        git(&far, &["init", "--quiet", "--bare", &branch]);
        git(
            &folder,
            &["remote", "add", "origin", &far.to_string_lossy()],
        );
        git(
            &folder,
            &["push", "--quiet", "origin", &format!("main:{default}")],
        );
        (folder, far)
    }
}

impl Viewer {
    async fn remote(&mut self, session: &str) -> Remote {
        let session = session.to_owned();
        match self.ok(Request::InspectRemote { session }).await {
            Reply::Remote(remote) => remote,
            reply => panic!("unexpected {reply:?}"),
        }
    }

    async fn error(&mut self, request: Request) -> String {
        self.request(request).await.unwrap_err().message
    }
}

fn set_author(folder: &Path) {
    for (name, value) in [
        ("user.name", "T"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(folder, &["config", name, value]);
    }
}

fn add_hook(folder: &Path, name: &str, script: &str) {
    let hooks = folder.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    write_script(&hooks.join(name), &format!("#!/bin/sh\n{script}\n"));
}

fn commit_files(session: &str, changes: &Changes, message: &str, paths: &[&str]) -> Request {
    Request::Commit {
        session: session.to_owned(),
        snapshot: changes.snapshot.clone(),
        message: message.to_owned(),
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn push(session: &str) -> Request {
    let session = session.to_owned();
    Request::Push { session }
}

fn pull_request(session: &str, title: &str) -> Request {
    Request::OpenPullRequest {
        session: session.to_owned(),
        new: NewPullRequest {
            title: title.to_owned(),
            body: "- one\n- \"two\" & $three".to_owned(),
            draft: true,
            repository: "me/far".to_owned(),
            into: "main".to_owned(),
        },
    }
}

#[tokio::test]
async fn a_commit_has_exactly_the_chosen_files() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    set_author(&folder);
    write(&folder, "old.txt", "a\nb\nc\nd\ne\n");
    write(&folder, "gone.txt", "to be\ndeleted\n");
    commit(&folder, "More files");
    // A program that a hook starts goes on, and is not waited for.
    let hook = "echo ran >> \"$(git rev-parse --show-toplevel)/.variables\"; sleep 20 &";
    add_hook(&folder, "pre-commit", hook);
    add_hook(&folder, "post-checkout", "sleep 20 &");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;

    std::fs::rename(root.join("old.txt"), root.join("new name.txt")).unwrap();
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    write(&root, "notes.txt", "changed\n");
    write(&root, ":(top)*", "1\n");
    write(&root, "later.txt", "1\n");
    write(&root, "staged.txt", "1\n");
    stage(&root, "staged.txt");
    write(&root, "staged.txt", "1\n2\n");
    let changes = viewer.changes(&id).await;
    let message = "# Not a comment\n\n-- and a body";
    let chosen = ["new name.txt", "gone.txt", ":(top)*"];
    let Reply::Changes(after) = viewer
        .ok(commit_files(&id, &changes, message, &chosen))
        .await
    else {
        panic!("no changes");
    };
    assert_eq!(titles(&after), ["# Not a comment"]);
    let left = ["later.txt", "notes.txt", "staged.txt"];
    assert_eq!(file_names(&after.uncommitted), left);
    assert_eq!(git(&root, &["log", "-1", "--format=%B"]), message);
    let committed = git(&root, &["show", "--name-status", "--format=", "HEAD"]);
    assert_eq!(
        committed,
        "A\t:(top)*\nD\tgone.txt\nR100\told.txt\tnew name.txt"
    );
    assert_eq!(lines(root.join(".variables")), ["ran"]);
    // What the agent had staged still is, in the version that it staged.
    assert_eq!(git(&root, &["show", ":staged.txt"]), "1");
    let status = git(&root, &["status", "--porcelain"]);
    assert_eq!(status, "M notes.txt\nAM staged.txt\n?? later.txt");
}

#[tokio::test]
async fn files_folders_and_links_can_replace_each_other() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    set_author(&folder);
    write(&folder, "tool", "a\nb\nc\nd\n");
    write(&folder, "parts/one.txt", "1\n");
    write(&folder, "parts/two.txt", "2\n");
    commit(&folder, "More files");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    std::fs::remove_file(root.join("tool")).unwrap();
    write(&root, "tool/main", "a\nb\nc\nd\n");
    write(&root, "tool/help", "new\n");
    std::fs::remove_dir_all(root.join("parts")).unwrap();
    write(&root, "parts", "1 and 2\n");
    std::os::unix::fs::symlink("nowhere", root.join("link")).unwrap();
    let index = || git(&root, &["ls-files", "--stage"]);
    let (before, changes) = (index(), viewer.changes(&id).await);
    let moved = ChangeKind::Renamed {
        from: "tool".to_owned(),
    };
    assert!(changes.uncommitted.iter().any(|file| file.kind == moved));

    add_hook(&folder, "pre-commit", "exit 1");
    let all = file_names(&changes.uncommitted);
    for files in [&all[..], &["tool/help"]] {
        viewer.error(commit_files(&id, &changes, "No", files)).await;
        assert_eq!(index(), before, "{files:?}");
    }
    add_hook(&folder, "pre-commit", "exit 0");
    viewer
        .ok(commit_files(&id, &changes, "Turn both around", &all))
        .await;
    assert_eq!(viewer.changes(&id).await.uncommitted, []);
    let files = git(&root, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(files, "link\nnotes.txt\nparts\ntool/help\ntool/main");

    // Git cannot take the old file away alone.
    std::fs::remove_file(root.join("parts")).unwrap();
    write(&root, "parts/three.txt", "3\n");
    write(&root, "parts.txt", "only a similar name\n");
    let (before, changes) = (index(), viewer.changes(&id).await);
    let alone = commit_files(&id, &changes, "No", &["parts", "parts.txt"]);
    let error = viewer.error(alone).await;
    assert!(error.starts_with("parts is a folder now"), "{error}");
    assert_eq!(index(), before);
}

#[tokio::test]
async fn a_commit_is_refused_if_the_user_saw_something_else() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    set_author(&folder);
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "a.txt", "1\n");
    write(&root, "b.txt", "1\n");
    let changes = viewer.changes(&id).await;
    let chosen = |message: &str, paths: &[&str]| commit_files(&id, &changes, message, paths);
    for wrong in [
        chosen(" \n", &["a.txt"]),
        chosen("Nothing", &[]),
        chosen("Unchanged", &["notes.txt"]),
        chosen("Outside", &["../../repo/notes.txt"]),
    ] {
        assert_eq!(viewer.refused(wrong).await, ErrorCode::Failed);
    }

    write(&root, "a.txt", "2\n");
    let request = chosen("Both", &["a.txt", "b.txt"]);
    assert_eq!(viewer.refused(request).await, ErrorCode::ChangedSince);
    std::fs::remove_file(root.join("b.txt")).unwrap();
    let request = chosen("Gone", &["b.txt"]);
    assert_eq!(viewer.refused(request).await, ErrorCode::ChangedSince);
    write(&root, "b.txt", "1\n");
    // Another file changing does not matter.
    viewer.ok(chosen("Only one", &["b.txt"])).await;
    assert_eq!(git(&root, &["show", "HEAD:b.txt"]), "1");
    write(&root, "a.txt", "1\n");
    // The first commit made this list old.
    let request = chosen("Again", &["a.txt"]);
    assert_eq!(viewer.refused(request).await, ErrorCode::ChangedSince);
    // So does a commit by the agent, even if the chosen file is the same as before.
    let changes = viewer.changes(&id).await;
    write(&root, "c.txt", "1\n");
    stage(&root, "c.txt");
    git(&root, &["commit", "--quiet", "-m", "By the agent"]);
    let request = commit_files(&id, &changes, "Again", &["a.txt"]);
    assert_eq!(viewer.refused(request).await, ErrorCode::ChangedSince);
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "3");
}

#[tokio::test]
async fn a_failing_hook_changes_nothing_and_says_why() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    set_author(&folder);
    add_hook(
        &folder,
        "pre-commit",
        "echo 'line 3: no semicolon' >&2; exit 1",
    );
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "new.txt", "1\n");
    write(&root, "notes.txt", "changed\n");
    let status = git(&root, &["status", "--porcelain"]);
    let changes = viewer.changes(&id).await;
    let request = commit_files(&id, &changes, "Try", &["new.txt", "notes.txt"]);
    assert_eq!(viewer.error(request).await, "line 3: no semicolon");
    assert_eq!(git(&root, &["status", "--porcelain"]), status);
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "1");
}

#[tokio::test]
async fn a_commit_and_a_turn_never_overlap() {
    let world = World::new().await;
    let folder = world.repository("repo", &(script(Agent::Claude, "stream") + "hold 4\n"));
    set_author(&folder);
    add_hook(
        &folder,
        "pre-commit",
        "touch .variables; i=0; while [ ! -e .release ] && [ $((i += 1)) -lt 2000 ]; do sleep 0.02; done",
    );
    let mut viewer = world.client("test").await;
    let info = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    viewer.until_state(&info.id, SessionState::Idle).await;
    write(&folder, "new.txt", "1\n");
    let changes = viewer.changes(&info.id).await;
    let request = commit_files(&info.id, &changes, "Slow", &["new.txt"]);

    let mut other = world.client("other").await;
    let slow = tokio::spawn({
        let request = request.clone();
        async move { other.request(request).await }
    });
    let hook_runs = async {
        while !folder.join(".variables").exists() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(LIMIT, hook_runs).await.expect("no commit");
    assert_eq!(viewer.refused(request.clone()).await, ErrorCode::Failed);
    assert_eq!(viewer.refused(prompt(&info.id)).await, ErrorCode::Failed);
    std::fs::write(folder.join(".release"), "").unwrap();
    slow.await.unwrap().unwrap();
    assert_eq!(git(&folder, &["rev-list", "--count", "HEAD"]), "2");
    std::fs::remove_file(folder.join(".release")).unwrap();

    viewer.prompt(&info.id).await;
    write(&folder, "new.txt", "2\n");
    let changes = viewer.changes(&info.id).await;
    let request = commit_files(&info.id, &changes, "Too early", &["new.txt"]);
    assert_eq!(viewer.refused(request).await, ErrorCode::TurnRunning);
}

#[tokio::test]
async fn a_push_sends_only_the_sessions_branch() {
    let world = World::new().await;
    let (folder, far) = world.with_remote("main");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    // Settings that make a plain `git push` go somewhere else.
    git(&root, &["config", "push.default", "upstream"]);
    git(&root, &["config", "push.followTags", "true"]);
    git(
        &root,
        &["config", "branch.sente/claude-1.merge", "refs/heads/main"],
    );
    git(&root, &["config", "branch.sente/claude-1.remote", "origin"]);
    git(
        &root,
        &[
            "config",
            "remote.origin.push",
            "+refs/heads/sente/claude-1:refs/heads/main",
        ],
    );
    // An empty branch would only be in the way.
    let error = viewer.error(push(&id)).await;
    assert!(error.contains("nothing to push"), "{error}");
    write(&root, "a.txt", "1\n");
    commit(&root, "One");
    git(&root, &["tag", "-a", "v1", "-m", "v1"]);
    let main = git(&far, &["rev-parse", "main"]);

    let remote = viewer.remote(&id).await;
    assert_eq!(remote.unpushed, Unpushed::NewBranch { commits: 1 });
    assert_eq!(remote.default_branch.as_deref(), Some("main"));
    assert_eq!(
        (remote.branch.as_str(), remote.refusal),
        ("sente/claude-1", None)
    );
    let Reply::Remote(remote) = viewer.ok(push(&id)).await else {
        panic!("no remote");
    };
    assert_eq!(remote.unpushed, Unpushed::Nothing);
    let branches = git(&far, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(branches, "refs/heads/main\nrefs/heads/sente/claude-1");
    assert_eq!(git(&far, &["rev-parse", "main"]), main);

    write(&root, "a.txt", "2\n");
    commit(&root, "Two");
    let remote = viewer.remote(&id).await;
    assert_eq!(remote.unpushed, Unpushed::Commits { commits: 1 });
    // Someone else's commit on the branch must not get lost.
    let author = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
    let theirs = [
        "commit-tree",
        "main^{tree}",
        "-p",
        "sente/claude-1",
        "-m",
        "Theirs",
    ];
    let theirs = git(&far, &[&author[..], &theirs[..]].concat());
    git(&far, &["update-ref", "refs/heads/sente/claude-1", &theirs]);
    assert_eq!(viewer.remote(&id).await.unpushed, Unpushed::Diverged);
    assert_eq!(viewer.refused(push(&id)).await, ErrorCode::Failed);
    assert_eq!(git(&far, &["rev-parse", "sente/claude-1"]), theirs);
}

#[tokio::test]
async fn the_default_branch_is_never_pushed() {
    let world = World::new().await;
    let (folder, far) = world.with_remote("trunk");
    let mut viewer = world.client("test").await;
    let info = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    let id = info.id;
    // This repository still believes that the default is another one.
    git(
        &folder,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&folder, &["branch", "--quiet", "-m", "trunk"]);
    write(&folder, "a.txt", "1\n");
    commit(&folder, "One");
    let before = git(&far, &["rev-parse", "trunk"]);
    let refusal = viewer.remote(&id).await.refusal.unwrap();
    assert!(refusal.contains("trunk is the default branch"), "{refusal}");
    assert_eq!(viewer.error(push(&id)).await, refusal);
    assert_eq!(git(&far, &["rev-parse", "trunk"]), before);

    // An empty server has no default branch yet, and the first push would decide it.
    let empty = world.folder.join("empty.git");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "--quiet", "--bare"]);
    git(
        &folder,
        &["remote", "set-url", "origin", &empty.to_string_lossy()],
    );
    let error = viewer.error(push(&id)).await;
    assert!(error.contains("does not say"), "{error}");
    assert_eq!(git(&empty, &["for-each-ref"]), "");

    git(
        &folder,
        &[
            "remote",
            "set-url",
            "origin",
            "http://me:secret@127.0.0.1:9/a.git",
        ],
    );
    let error = viewer.error(push(&id)).await;
    assert!(
        error.contains("127.0.0.1") && !error.contains("secret"),
        "{error}"
    );
    git(&folder, &["remote", "remove", "origin"]);
    let error = viewer.error(push(&id)).await;
    assert!(error.contains("no remote"), "{error}");
}

#[tokio::test]
async fn a_pull_request_is_opened_once() {
    let world = World::new().await;
    let (folder, _) = world.with_remote("main");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "a.txt", "1\n");
    commit(&root, "One");
    let PullRequests::Unavailable { reason } = viewer.remote(&id).await.pull_requests else {
        panic!("gh is not there");
    };
    assert!(reason.contains("https://cli.github.com"), "{reason}");
    // Everything else works without it.
    viewer.ok(push(&id)).await;

    let not_ours =
        r#"[{"number":3,"url":"u","title":"T","isDraft":false,"isCrossRepository":true}]"#;
    world.add_gh(not_ours);
    let expected = PullRequests::Available {
        repository: "me/far".to_owned(),
        open: None,
    };
    assert_eq!(viewer.remote(&id).await.pull_requests, expected);
    write(&root, "a.txt", "2\n");
    commit(&root, "Two");
    let error = viewer.error(pull_request(&id, "Title")).await;
    assert!(error.contains("not pushed"), "{error}");
    viewer.ok(push(&id)).await;
    assert_eq!(
        viewer.refused(pull_request(&id, " ")).await,
        ErrorCode::Failed
    );

    let mut other = world.client("other").await;
    let title = "--title with \"quotes\"";
    let (first, second) = tokio::join!(
        viewer.request(pull_request(&id, title)),
        other.request(pull_request(&id, title)),
    );
    let ((Ok(created), Err(_)) | (Err(_), Ok(created))) = (first, second) else {
        panic!("not exactly one");
    };
    let url = "https://github.example/me/far/pull/7";
    let Reply::PullRequest(PullRequest {
        number, url: got, ..
    }) = created
    else {
        panic!("unexpected {created:?}");
    };
    assert_eq!((number, got.as_str()), (7, url));
    let error = viewer.error(pull_request(&id, title)).await;
    assert!(error.contains(url), "{error}");
    let asked = world.asked_gh("pr create");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0],
        [
            "pr",
            "create",
            "--repo=https://github.example/me/far",
            "--head=sente/claude-1",
            "--base=main",
            "--title=--title with \"quotes\"",
            "--body=- one",
            "- \"two\" & $three",
            "--draft"
        ]
    );

    let logged_out = "#!/bin/sh\necho 'To get started, please run:  gh auth login' >&2; exit 4\n";
    write_script(&world.folder.join("bin/gh"), logged_out);
    let PullRequests::Unavailable { reason } = viewer.remote(&id).await.pull_requests else {
        panic!("not logged in");
    };
    let expected = "No pull requests for /";
    assert!(
        reason.starts_with(expected) && reason.ends_with("gh auth login"),
        "{reason}"
    );
}
