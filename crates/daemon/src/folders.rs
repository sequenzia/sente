//! Finds the project a folder belongs to, and creates and removes worktrees.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail, ensure};
use sente_core::adapter::Agent;
use sente_core::api::{ApiError, ErrorCode, FolderList, Place, Subfolder, Worktree};
use sente_core::environment::{Environment, Login};
use tokio::process::Command;

use crate::programs::{HOOK_LIMIT, finish};

const BRANCH_PREFIX: &str = "sente/";

/// macOS asks the user for permission as soon as a program looks inside one of these.
const PROTECTED: [&str; 3] = ["Desktop", "Documents", "Downloads"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// The top folder of the working tree, or the folder itself outside Git.
    pub root: PathBuf,
    /// The main repository, which is another folder than `root` in a linked worktree.
    pub project: PathBuf,
    pub is_repository: bool,
}

/// The full path of an existing folder. `~` is the user's home folder, as in a shell.
pub fn resolve(path: &Path) -> Result<PathBuf> {
    let full = match (path.strip_prefix("~"), std::env::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_owned(),
    };
    ensure!(
        full.is_absolute(),
        "{} is not a full path. It has to start with / or ~",
        path.display()
    );
    let full = match full.canonicalize() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            bail!("{} does not exist", path.display())
        }
        full => full.with_context(|| format!("could not open {}", path.display()))?,
    };
    ensure!(full.is_dir(), "{} is not a folder", path.display());
    Ok(full)
}

/// Can wait for a long time, because macOS may first ask the user for permission.
pub fn list(path: &Path) -> Result<FolderList> {
    let folder = resolve(path)?;
    let is_home = std::env::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .is_some_and(|home| home == folder);
    let entries = std::fs::read_dir(&folder)
        .with_context(|| format!("could not look into {}", folder.display()))?;
    let mut subfolders: Vec<_> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            // Paths are sent as text, so a name that is not valid text cannot be used.
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path();
            if name.starts_with('.') || !path.is_dir() {
                return None;
            }
            let is_protected = is_home && PROTECTED.contains(&name.as_str());
            Some(Subfolder {
                is_repository: !is_protected && path.join(".git").exists(),
                folder: Place::local(path),
                name,
            })
        })
        .collect();
    subfolders.sort_by_cached_key(|subfolder| subfolder.name.to_lowercase());
    Ok(FolderList {
        parent: folder.parent().map(Place::local),
        folder: Place::local(folder),
        subfolders,
    })
}

/// Runs Git with the user's own environment, which their hooks and filters may need.
#[derive(Clone, Copy)]
pub struct Git<'a>(pub &'a Environment);

impl Git<'_> {
    pub fn command(&self, folder: &Path, variables: &[(&str, OsString)]) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(folder)
            .envs(variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        self.0.apply(&mut command, Login::AgentDefault);
        command
    }

    pub async fn run(&self, folder: &Path, args: &[&str]) -> Result<String> {
        let mut command = self.command(folder, &[]);
        command.args(args);
        // Creating a worktree runs a hook too.
        let output = finish(command, HOOK_LIMIT, &[]).await;
        let output = output.with_context(|| format!("git {} failed", args[0]))?;
        ensure!(
            output.status.success(),
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    }

    /// The commit that `root` is on, or an empty tree before the first one.
    pub async fn start(&self, root: &Path) -> Result<String> {
        let head = ["rev-parse", "--quiet", "--verify", "HEAD^{commit}"];
        match self.run(root, &head).await {
            Ok(commit) => Ok(commit),
            Err(_) => self.empty_tree(root).await,
        }
    }

    /// Its ID depends on the kind of repository.
    pub async fn empty_tree(&self, root: &Path) -> Result<String> {
        self.run(root, &["hash-object", "-t", "tree", "--stdin"])
            .await
    }

    pub async fn inspect(&self, path: &Path) -> Result<Folder> {
        let path = resolve(path)?;
        let query = [
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ];
        let Ok(output) = self.run(&path, &query).await else {
            return Ok(Folder {
                root: path.clone(),
                project: path.clone(),
                path,
                is_repository: false,
            });
        };
        let (root, common) = output.split_once('\n').context("unexpected git output")?;
        let (root, common) = (PathBuf::from(root), Path::new(common));
        // A submodule keeps its data inside the outer repository, and is its own project.
        let project = match common.parent() {
            Some(parent) if common.ends_with(".git") => parent.to_owned(),
            _ => root.clone(),
        };
        Ok(Folder {
            path,
            root,
            project,
            is_repository: true,
        })
    }

    /// Creates a worktree from the commit that `folder` is on, and returns the same folder in it.
    /// Without a name, uses the first free number for this agent.
    pub async fn add_worktree(
        &self,
        folder: &Folder,
        worktrees: &Path,
        agent: Agent,
        name: Option<&str>,
    ) -> Result<(Folder, Worktree)> {
        ensure!(
            folder.is_repository,
            "{} is not in a Git repository, so it cannot have worktrees",
            folder.path.display()
        );
        let repository = folder
            .project
            .file_name()
            .context("the project has no name")?;
        let worktrees = worktrees.join(repository);
        let name = match name {
            Some(name) => {
                check_name(name)?;
                name.to_owned()
            }
            None => self.free_name(folder, &worktrees, agent).await?,
        };
        let root = worktrees.join(&name);
        ensure!(!root.exists(), "a worktree named {name} already exists");
        std::fs::create_dir_all(&worktrees)?;

        let branch = format!("{BRANCH_PREFIX}{name}");
        let target = root.to_string_lossy();
        let add = ["worktree", "add", "--quiet", "-b", &branch, &target];
        self.run(&folder.root, &add).await?;

        let inside = folder
            .path
            .strip_prefix(&folder.root)
            .unwrap_or(Path::new(""));
        let path = match root.join(inside) {
            path if path.is_dir() => path,
            _ => root.clone(),
        };
        Ok((
            self.inspect(&path).await?,
            Worktree {
                name,
                branch,
                removed: false,
            },
        ))
    }

    async fn free_name(&self, folder: &Folder, worktrees: &Path, agent: Agent) -> Result<String> {
        let agent = match agent {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        };
        let pattern = format!("{BRANCH_PREFIX}*");
        let list = ["branch", "--format=%(refname:short)", "--list", &pattern];
        let branches = self.run(&folder.root, &list).await?;
        for number in 1.. {
            let name = format!("{agent}-{number}");
            let branch = format!("{BRANCH_PREFIX}{name}");
            if !worktrees.join(&name).exists() && !branches.lines().any(|line| line == branch) {
                return Ok(name);
            }
        }
        bail!("there is no free name for a worktree")
    }

    /// Fails if removing this worktree would lose changes.
    pub async fn check_committed(&self, root: &Path) -> Result<(), ApiError> {
        let changes = self.run(root, &["status", "--porcelain"]).await?;
        if changes.is_empty() {
            return Ok(());
        }
        let count = changes.lines().count();
        let files = if count == 1 { "file" } else { "files" };
        Err(ApiError::new(
            ErrorCode::UncommittedChanges,
            format!("The worktree has uncommitted changes in {count} {files}."),
        ))
    }

    /// Removes a worktree and keeps its branch. Git refuses this if there are changes, unless
    /// they are to be discarded.
    pub async fn remove_worktree(
        &self,
        project: &Path,
        root: &Path,
        discard_changes: bool,
    ) -> Result<()> {
        let root = root.to_string_lossy();
        let mut remove = vec!["worktree", "remove"];
        if discard_changes {
            remove.push("--force");
        }
        remove.push(&root);
        self.run(project, &remove).await?;
        Ok(())
    }
}

/// The name becomes a folder and part of a branch name.
fn check_name(name: &str) -> Result<()> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    ensure!(
        name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name.chars().all(allowed)
            && !name.contains("..")
            && !name.ends_with('.')
            && !name.ends_with(".lock"),
        "a worktree name can only have letters, digits, dots, dashes and underscores"
    );
    Ok(())
}
