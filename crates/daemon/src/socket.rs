//! The only code that knows how clients reach the daemon. Windows needs a named pipe here (Phase 5).

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use anyhow::{Context, Result};
    use tokio::net::UnixListener;
    pub use tokio::net::UnixStream as Stream;

    pub struct Listener(UnixListener);

    impl Listener {
        /// Replaces a socket left by a crash, so the caller must hold the daemon's lock.
        pub fn bind(path: &Path) -> Result<Self> {
            std::fs::remove_file(path).ok();
            let listener = UnixListener::bind(path)
                .with_context(|| format!("could not listen on {}", path.display()))?;
            std::fs::set_permissions(path, Permissions::from_mode(0o600))?;
            Ok(Self(listener))
        }

        pub async fn accept(&self) -> Result<Stream> {
            Ok(self.0.accept().await?.0)
        }
    }

    /// Returns `None` if no daemon is listening.
    pub async fn connect(path: &Path) -> Option<Stream> {
        Stream::connect(path).await.ok()
    }
}

#[cfg(windows)]
pub use windows::*;

#[cfg(windows)]
mod windows {
    use std::path::Path;

    use anyhow::{Result, bail};
    pub use tokio::io::DuplexStream as Stream;

    pub struct Listener;

    impl Listener {
        pub fn bind(_path: &Path) -> Result<Self> {
            bail!("the daemon does not run on Windows yet")
        }

        pub async fn accept(&self) -> Result<Stream> {
            std::future::pending().await
        }
    }

    pub async fn connect(_path: &Path) -> Option<Stream> {
        None
    }
}
