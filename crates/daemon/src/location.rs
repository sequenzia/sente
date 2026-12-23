//! Where the daemon keeps its files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Puts everything in one other folder, for tests.
const OVERRIDE: &str = "SENTE_DATA_DIR";

#[derive(Debug, Clone)]
pub struct Location {
    data: PathBuf,
    /// Has no spaces in its path, because some build tools cannot handle them.
    pub worktrees: PathBuf,
}

impl Location {
    /// The location for the current user.
    pub fn of_user() -> Result<Self> {
        if let Some(folder) = std::env::var_os(OVERRIDE) {
            return Ok(Self::in_folder(Path::new(&folder)));
        }
        let home = std::env::home_dir().context("the home folder is unknown")?;
        let data = if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Sente")
        } else if cfg!(windows) {
            home.join("AppData/Local/Sente")
        } else {
            home.join(".local/share/sente")
        };
        Ok(Self {
            data,
            worktrees: home.join(".sente/worktrees"),
        })
    }

    pub fn in_folder(folder: &Path) -> Self {
        Self {
            data: folder.to_owned(),
            worktrees: folder.join("worktrees"),
        }
    }

    /// Creates the data folder, readable only by the user.
    pub fn create(&self) -> Result<()> {
        std::fs::create_dir_all(&self.data)
            .with_context(|| format!("could not create {}", self.data.display()))?;
        #[cfg(unix)]
        {
            use std::fs::Permissions;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.data, Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    pub fn socket(&self) -> PathBuf {
        self.data.join("daemon.sock")
    }

    pub fn log(&self) -> PathBuf {
        self.data.join("daemon.log")
    }

    pub(crate) fn lock(&self) -> PathBuf {
        self.data.join("daemon.lock")
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.data.join("sente.db")
    }
}
