//! Finds the project a folder belongs to, and creates and removes worktrees.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use sente_core::adapter::Agent;
use sente_core::api::{ApiError, ErrorCode, Worktree};
use sente_core::environment::{Environment, Login};
use tokio::process::Command;

const BRANCH_PREFIX: &str = "sente/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// The top folder of the working tree, or the folder itself outside Git.
    pub root: PathBuf,
    /// The main repository, which is another folder than `root` in a linked worktree.
    pub project: PathBuf,
    pub is_repository: bool,
}

/// Runs Git with the user's own environment, which their hooks and filters may need.
pub struct Git<'a>(pub &'a Environment);

impl Git<'_> {
    async fn run(&self, folder: &Path, args: &[&str]) -> Result<String> {
        let mut command = Command::new("git");
        command.args(args).current_dir(folder);
        self.0.apply(&mut command, Login::AgentDefault);
        let output = command.output().await.context("could not run git")?;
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

    pub async fn inspect(&self, path: &Path) -> Result<Folder> {
        let path = path
            .canonicalize()
            .with_context(|| format!("could not open {}", path.display()))?;
        ensure!(path.is_dir(), "{} is not a folder", path.display());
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
