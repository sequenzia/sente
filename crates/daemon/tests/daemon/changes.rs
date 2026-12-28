//! What a session changed.

use sente_core::api::{Change, ChangeKind, ChangedFile, ChangedLines, Changes, Since};

use super::*;

impl Viewer {
    pub async fn changes(&mut self, session: &str) -> Changes {
        let session = session.to_owned();
        match self.ok(Request::ListChanges { session }).await {
            Reply::Changes(changes) => changes,
            reply => panic!("unexpected {reply:?}"),
        }
    }

    async fn change(&mut self, session: &str, changes: &Changes, path: &str) -> Change {
        match self
            .ok(show(session, changes, Since::LastCommit, path))
            .await
        {
            Reply::Change(change) => change,
            reply => panic!("unexpected {reply:?}"),
        }
    }
}

fn show(session: &str, changes: &Changes, since: Since, path: &str) -> Request {
    Request::ShowChange {
        session: session.to_owned(),
        snapshot: changes.snapshot.clone(),
        since,
        path: path.to_owned(),
    }
}

fn file(path: &str, kind: ChangeKind, lines: Option<(u32, u32)>) -> ChangedFile {
    ChangedFile {
        path: path.to_owned(),
        kind,
        lines: lines.map(|(added, removed)| ChangedLines { added, removed }),
    }
}

pub fn write(root: &Path, name: &str, content: impl AsRef<[u8]>) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

pub fn commit(root: &Path, message: &str) {
    git(root, &["add", "--all"]);
    let author = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
    let commit = [
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        message,
    ];
    git(root, &[&author[..], &commit[..]].concat());
}

pub fn stage(root: &Path, name: &str) {
    git(root, &["add", "--", name]);
}

/// Everything Git has stored about this repository, with the time of each change. Objects have no
/// time here, because Git renews it when it needs one that is already there.
fn stored(repository: &Path) -> Vec<String> {
    let output = Command::new("find")
        .arg(repository.join(".git"))
        .args(["-exec", "stat", "-f", "%N %z %Fm", "{}", "+"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let without_time = |line: &str| match line.contains("/objects/") {
        true => line.rsplit_once(' ').unwrap().0.to_owned(),
        false => line.to_owned(),
    };
    let mut all: Vec<_> = text.lines().map(without_time).collect();
    all.sort();
    all
}

/// Starts a session in a worktree of its own, and returns that worktree.
pub async fn in_worktree(viewer: &mut Viewer, folder: &Path) -> (String, PathBuf) {
    let workspace = Workspace::NewWorktree { name: None };
    let info = viewer.start(Agent::Claude, folder, workspace).await;
    viewer.until_state(&info.id, SessionState::Idle).await;
    (info.id, info.folder.path)
}

pub fn titles(changes: &Changes) -> Vec<&str> {
    let commits = changes.commits.iter();
    commits.map(|commit| commit.title.as_str()).collect()
}

pub fn file_names(files: &[ChangedFile]) -> Vec<&str> {
    files.iter().map(|file| file.path.as_str()).collect()
}

#[tokio::test]
async fn every_kind_of_change_is_listed_and_nothing_is_touched() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    write(&folder, "gone.txt", "to be\ndeleted\n");
    write(&folder, "old name.txt", "a\nb\nc\nd\ne\n");
    write(&folder, "picture.bin", [0, 1, 2]);
    commit(&folder, "More files");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    let changes = viewer.changes(&id).await;
    assert_eq!((changes.commits, changes.since_start), (vec![], vec![]));
    assert_eq!(changes.branch.as_deref(), Some("sente/claude-1"));
    assert!(!changes.shared);

    // The agent commits some of its work, has staged a part, and leaves the rest.
    write(&root, "notes.txt", "hello\nworld\n");
    commit(&root, "Greet\n\nWith a body");
    write(&root, "notes.txt", "hello\nworld\n!\n");
    write(&root, "staged.txt", "1\n");
    stage(&root, "staged.txt");
    write(&root, "staged.txt", "1\n2\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    std::fs::rename(root.join("old name.txt"), root.join("neu – é.txt")).unwrap();
    write(&root, "picture.bin", [0, 1, 2, 3, 4]);
    write(&root, "deep/line\nbreak.txt", "x\n");
    write(&root, ":(top)*", "magic\n");
    write(&root, ".stand-in", "ignored");

    // Git holds this while an agent commits.
    let lock = folder.join(".git/worktrees/claude-1/index.lock");
    std::fs::write(&lock, "").unwrap();
    let before = stored(&folder);
    let changes = viewer.changes(&id).await;

    let from = "old name.txt".to_owned();
    let uncommitted = |notes| {
        [
            file(":(top)*", ChangeKind::Added, Some((1, 0))),
            file("deep/line\nbreak.txt", ChangeKind::Added, Some((1, 0))),
            file("gone.txt", ChangeKind::Deleted, Some((0, 2))),
            file(
                "neu – é.txt",
                ChangeKind::Renamed { from: from.clone() },
                Some((0, 0)),
            ),
            file("notes.txt", ChangeKind::Changed, Some((notes, 0))),
            file("picture.bin", ChangeKind::Changed, None),
            file("staged.txt", ChangeKind::Added, Some((2, 0))),
        ]
    };
    assert_eq!(changes.uncommitted, uncommitted(1));
    assert_eq!(changes.since_start, uncommitted(2));
    assert_eq!(titles(&changes), ["Greet"]);
    assert_eq!(changes.problems, Vec::<String>::new());

    let text = |patch: &str| Change::Text {
        patch: patch.to_owned(),
    };
    for (path, change) in [
        ("notes.txt", text("@@ -1,2 +1,3 @@\n hello\n world\n+!\n")),
        ("gone.txt", text("@@ -1,2 +0,0 @@\n-to be\n-deleted\n")),
        ("neu – é.txt", text("")),
        ("deep/line\nbreak.txt", text("@@ -0,0 +1 @@\n+x\n")),
        (":(top)*", text("@@ -0,0 +1 @@\n+magic\n")),
        (
            "picture.bin",
            Change::Binary {
                before: Some(3),
                after: Some(5),
            },
        ),
    ] {
        assert_eq!(viewer.change(&id, &changes, path).await, change, "{path:?}");
    }
    let since_start = show(&id, &changes, Since::Start, "notes.txt");
    let Reply::Change(Change::Text { patch }) = viewer.ok(since_start).await else {
        panic!("no text");
    };
    assert_eq!(patch, "@@ -1 +1,3 @@\n hello\n+world\n+!\n");

    let after = stored(&folder);
    let touched = after.iter().filter(|line| !before.contains(line));
    assert_eq!(touched.collect::<Vec<_>>(), Vec::<&String>::new());
    assert_eq!(after.len(), before.len());
}

#[tokio::test]
async fn a_client_keeps_seeing_the_state_it_asked_for() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "notes.txt", "first\n");
    let first = viewer.changes(&id).await;
    write(&root, "notes.txt", "second\n");
    let second = viewer.changes(&id).await;
    assert_ne!(first.snapshot, second.snapshot);
    for (changes, word) in [(&first, "first"), (&second, "second")] {
        let Change::Text { patch } = viewer.change(&id, changes, "notes.txt").await else {
            panic!("no text");
        };
        assert_eq!(patch, format!("@@ -1 +1 @@\n-hello\n+{word}\n"));
    }

    let unknown = show(&id, &first, Since::Start, "other.txt");
    assert_eq!(viewer.refused(unknown).await, ErrorCode::Failed);
    // Only the last few are kept, so that they do not fill the disk.
    for number in 0..4 {
        write(&root, "notes.txt", number.to_string());
        viewer.changes(&id).await;
    }
    let old = show(&id, &first, Since::Start, "notes.txt");
    assert_eq!(viewer.refused(old).await, ErrorCode::ChangedSince);
    let kept = std::fs::read_dir(world.folder.join("data/changes").join(&id)).unwrap();
    assert_eq!(kept.count(), 8, "each one is a folder and its name");
}

#[tokio::test]
async fn a_state_keeps_its_name_until_something_changes() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "new.txt", "1\n");
    let first = viewer.changes(&id).await;
    write(&root, "new.txt", "2\n");
    let second = viewer.changes(&id).await;
    assert_ne!(first.snapshot, second.snapshot);

    // Someone who watches looks many times. That must not push out what others still look at.
    for _ in 0..6 {
        assert_eq!(viewer.changes(&id).await, second);
    }
    for (state, line) in [(&first, "+1"), (&second, "+2")] {
        let change = viewer.change(&id, state, "new.txt").await;
        assert!(matches!(change, Change::Text { patch } if patch.contains(line)));
    }

    // Several windows often look at the same time.
    let mut other = world.client("test").await;
    for count in 3..9 {
        write(&root, "new.txt", format!("{count}\n"));
        let (one, two) = tokio::join!(viewer.changes(&id), other.changes(&id));
        assert_eq!(one.snapshot, two.snapshot);
    }

    // The files are the same after a commit, but what is not committed is not.
    let last = viewer.changes(&id).await;
    commit(&root, "Count");
    assert_ne!(viewer.changes(&id).await.snapshot, last.snapshot);
}

#[tokio::test]
async fn what_git_cannot_read_or_show_is_said() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    let mut viewer = world.client("test").await;
    let info = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    write(&folder, "locked.txt", "secret\n");
    let no_one = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(folder.join("locked.txt"), no_one).unwrap();
    write(&folder, "open.txt", "text\n");
    write(&folder, "large.txt", "a line of text\n".repeat(300_000));
    let changes = viewer.changes(&info.id).await;
    assert!(changes.shared);
    assert_eq!(file_names(&changes.uncommitted), ["large.txt", "open.txt"]);
    let problems = changes.problems.join("\n");
    assert!(problems.contains("locked.txt"), "{problems}");
    let large = viewer.change(&info.id, &changes, "large.txt").await;
    assert_eq!(large, Change::TooLarge);

    let plain = world.folder.join("plain");
    std::fs::create_dir(&plain).unwrap();
    let info = viewer.start(Agent::Claude, &plain, Workspace::Folder).await;
    let session = info.id;
    let list = Request::ListChanges { session };
    assert_eq!(viewer.refused(list).await, ErrorCode::NoRepository);
}

#[tokio::test]
async fn work_of_others_on_the_default_branch_is_not_the_sessions() {
    let world = World::new().await;
    let folder = world.repository("repo", "");
    write(&folder, "earlier.txt", "from before the session\n");
    let mut viewer = world.client("test").await;
    let (id, root) = in_worktree(&mut viewer, &folder).await;
    write(&root, "mine.txt", "x\n");
    commit(&root, "Mine");

    commit(&folder, "Theirs");
    let changes = viewer.changes(&id).await;
    assert_eq!(file_names(&changes.since_start), ["mine.txt"]);
    let author = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
    let merge = ["merge", "--quiet", "--no-gpg-sign", "main"];
    git(&root, &[&author[..], &merge[..]].concat());
    let changes = viewer.changes(&id).await;
    assert_eq!(file_names(&changes.since_start), ["mine.txt"]);
    assert_eq!(
        titles(&changes),
        ["Merge branch 'main' into sente/claude-1", "Mine"]
    );

    // The same after moving the work onto the newest commit.
    git(&root, &["reset", "--quiet", "--hard", "main"]);
    write(&root, "mine.txt", "x\n");
    commit(&root, "Mine again");
    let changes = viewer.changes(&id).await;
    assert_eq!(titles(&changes), ["Mine again"]);

    // In the user's own folder, on the default branch, it is everything since the start.
    let info = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    write(&folder, "here.txt", "x\n");
    commit(&folder, "Here");
    let changes = viewer.changes(&info.id).await;
    assert_eq!(titles(&changes), ["Here"]);
    assert_eq!(file_names(&changes.since_start), ["here.txt"]);
}

#[tokio::test]
async fn a_repository_can_be_new() {
    let world = World::new().await;
    let folder = world.folder.join("new");
    std::fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "--quiet", "--initial-branch=main"]);
    let mut viewer = world.client("test").await;
    let info = viewer
        .start(Agent::Claude, &folder, Workspace::Folder)
        .await;
    viewer.until_state(&info.id, SessionState::Idle).await;
    // What the stand-in agent writes.
    write(&folder, ".gitignore", ".*\n");
    write(&folder, "first.txt", "x\n");
    let changes = viewer.changes(&info.id).await;
    assert_eq!(file_names(&changes.uncommitted), ["first.txt"]);
    assert_eq!(titles(&changes), Vec::<&str>::new());

    commit(&folder, "First");
    let changes = viewer.changes(&info.id).await;
    assert_eq!(changes.uncommitted, []);
    assert_eq!(file_names(&changes.since_start), ["first.txt"]);
    assert_eq!(titles(&changes), ["First"]);
}
