//! Throwaway Git repositories for agents to work in.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use uuid::Uuid;

/// A folder that is deleted when dropped.
///
/// It is not under the system's temporary folder, because Codex's sandbox lets agents write there
/// and would hide what it normally blocks.
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Creates a repository named `repo` with one commit.
    pub fn new() -> Result<Self> {
        let home = std::env::home_dir().context("no home folder")?;
        let root = home
            .join("Library/Caches/sente-probe")
            .join(Uuid::new_v4().to_string());
        let workspace = Self { root };
        let repo = workspace.repo();
        std::fs::create_dir_all(&repo)?;
        std::fs::write(repo.join("notes.txt"), "hello\n")?;
        git(&repo, &["init", "--quiet", "--initial-branch=main"])?;
        git(&repo, &["config", "user.name", "Sente Probe"])?;
        git(&repo, &["config", "user.email", "probe@example.invalid"])?;
        git(&repo, &["config", "commit.gpgsign", "false"])?;
        git(&repo, &["add", "."])?;
        git(&repo, &["commit", "--quiet", "--message=Start"])?;
        Ok(workspace)
    }

    /// The folder that contains the repository.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// Where [`Workspace::add_worktree`] puts its worktree.
    pub fn worktree(&self) -> PathBuf {
        self.root.join("worktree")
    }

    /// Adds a linked worktree on a new branch.
    pub fn add_worktree(&self) -> Result<PathBuf> {
        let worktree = self.worktree();
        let path = worktree.to_string_lossy();
        git(
            &self.repo(),
            &["worktree", "add", "--quiet", "-b", "probe", &path],
        )?;
        Ok(worktree)
    }

    /// Adds a local remote that has these branches as well as `main`.
    pub fn add_remote(&self, branches: &[String]) -> Result<PathBuf> {
        let remote = self.root.join("remote.git");
        let repo = self.repo();
        let path = remote.to_string_lossy();
        git(&self.root, &["init", "--quiet", "--bare", &path])?;
        git(&repo, &["remote", "add", "origin", &path])?;
        git(
            &repo,
            &["push", "--quiet", "--set-upstream", "origin", "main"],
        )?;
        for branch in branches {
            let target = format!("main:refs/heads/{branch}");
            git(&repo, &["push", "--quiet", "origin", &target])?;
        }
        Ok(remote)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

/// Runs Git in `folder` and returns what it printed.
pub fn git(folder: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(folder)
        .output()
        .context("could not run git")?;
    ensure!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
