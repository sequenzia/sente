//! Where the daemon keeps its files.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Puts everything in one other folder, for tests.
const OVERRIDE: &str = "SENTE_DATA_DIR";

#[derive(Debug, Clone)]
pub struct Location {
    data: PathBuf,
    /// Has no spaces in its path, because some build tools cannot handle them.
    pub worktrees: PathBuf,
    pub(crate) terminals: TerminalPlace,
}

/// Where Sente's own session of herdr-core lives, apart from the one the user may have.
#[derive(Debug, Clone)]
pub(crate) struct TerminalPlace {
    /// Short, because the path of a socket can only have 103 bytes on a Mac.
    folder: PathBuf,
    /// herdr-core also keeps its files in `folder`, and not where the user's are.
    pub contained: bool,
}

impl TerminalPlace {
    pub fn socket(&self) -> PathBuf {
        self.folder.join("hc.sock")
    }

    /// Tells herdr-core which session to use.
    pub fn variables(&self) -> Vec<(&'static str, OsString)> {
        let mut variables = vec![
            ("HC_SESSION", "sente".into()),
            ("HC_SOCKET", self.socket().into()),
        ];
        if self.contained {
            variables.push(("XDG_STATE_HOME", self.folder.clone().into()));
            variables.push(("XDG_CONFIG_HOME", self.folder.clone().into()));
        }
        variables
    }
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
            terminals: TerminalPlace {
                folder: home.join(".sente/terminals"),
                contained: false,
            },
        })
    }

    pub fn in_folder(folder: &Path) -> Self {
        Self {
            data: folder.to_owned(),
            worktrees: folder.join("worktrees"),
            terminals: TerminalPlace {
                folder: folder.to_owned(),
                contained: true,
            },
        }
    }

    /// Creates the folders for data and sockets, readable only by the user.
    pub fn create(&self) -> Result<()> {
        for folder in [&self.data, &self.terminals.folder] {
            std::fs::create_dir_all(folder)
                .with_context(|| format!("could not create {}", folder.display()))?;
            #[cfg(unix)]
            {
                use std::fs::Permissions;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(folder, Permissions::from_mode(0o700))?;
            }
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

    /// For what Git writes while the changes of a session are read. Nothing here has to last.
    pub(crate) fn changes(&self) -> PathBuf {
        self.data.join("changes")
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.data.join("sente.db")
    }
}
