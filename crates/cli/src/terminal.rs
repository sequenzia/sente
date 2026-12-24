//! Shows a session's terminal in the terminal that `sente` runs in. Several can show the same one,
//! and leaving does not stop the agent.

use std::io::{IsTerminal, Read, Write};
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use sente_core::api::{Colors, ErrorCode, Screen, SessionState};
use sente_core::frames::{FromTerminal, ToTerminal};
use sente_daemon::client::{Client, Terminal};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout_at};

use crate::keys::{Keys, Typed};
use crate::sessions::{overview, short};

/// How many lines from above the picture to print first, so that the user can scroll up to them.
const HISTORY: u32 = 1000;

/// How long the user's terminal may take to tell its colors.
const COLORS_LIMIT: Duration = Duration::from_millis(500);

/// The rest of an escape sequence follows at once. After this time, it was the Escape key.
const ESCAPE_LIMIT: Duration = Duration::from_millis(50);

/// Asks for the text and background colors. Every terminal answers the last question, so that one
/// marks the end.
const ASK_COLORS: &str = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[c";

const REPORT_FOCUS: &str = "\x1b[?1004h";

/// Turns off what a program may have turned on. First the drawing pause, the second screen and the
/// key modes of both screens, then the cursor keys, the mouse, focus and paste reports, and last
/// the cursor, the scroll region, the character set and the colors.
const RESET: &str = "\x1b[?2026l\x1b[?1049h\x1b[=0;1u\x1b[?1049l\x1b[=0;1u\x1b[>4;0m\x1b7\x1b[4l\
    \x1b[?1l\x1b[?6l\x1b[?66l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1005l\x1b[?1006l\
    \x1b[?1015l\x1b[?1016l\x1b[?2004l\x1b[?2031l\x1b[?2048l\x1b[?7h\x1b[?25h\x1b[r\x1b8\x1b[0 q\
    \x1b(B\x1b[0m\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\\r\n";

/// The user's terminal while it passes every key on.
pub struct Console {
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
    keys: Keys,
    colors: Option<Colors>,
    _raw: raw::Mode,
}

impl Console {
    pub async fn open() -> Result<Self> {
        ensure!(
            std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            "this only works in a terminal"
        );
        println!("Ctrl-\\ leaves, and the agent keeps running.");
        let raw = raw::Mode::enter()?;
        let (sender, typed) = mpsc::unbounded_channel();
        // Tokio's own reader would keep this program alive until the next key.
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = std::io::stdin().read(&mut bytes) {
                if sender.send(bytes[..count].to_vec()).is_err() {
                    return;
                }
            }
        });
        let mut console = Self {
            typed,
            keys: Keys::default(),
            colors: None,
            _raw: raw,
        };
        console.ask_colors().await;
        Ok(console)
    }

    async fn ask_colors(&mut self) {
        print(ASK_COLORS.as_bytes());
        let deadline = Instant::now() + COLORS_LIMIT;
        let (mut foreground, mut background) = (None, None);
        while let Ok(Some(bytes)) = timeout_at(deadline, self.typed.recv()).await {
            for typed in self.keys.read(&bytes) {
                match typed {
                    Typed::Foreground(color) => foreground = Some(color),
                    Typed::Background(color) => background = Some(color),
                    Typed::Attributes => {
                        self.colors =
                            foreground
                                .zip(background)
                                .map(|(foreground, background)| Colors {
                                    foreground,
                                    background,
                                });
                        return;
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn screen(&self) -> Result<Screen> {
        Ok(Screen {
            size: raw::size()?,
            colors: self.colors.clone(),
        })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        print(RESET.as_bytes());
    }
}

/// Shows the terminal until the user leaves or the program ends. Needs a new connection.
pub async fn show(
    mut client: Client,
    connection: Client,
    session: &str,
    mut console: Console,
) -> Result<()> {
    let attached = connection
        .attach(session, console.screen()?, HISTORY)
        .await?;
    let has_ended = match attached {
        Ok(terminal) => run(terminal, &mut console).await?,
        Err(error) if error.code == ErrorCode::TerminalEnded => true,
        Err(error) => bail!(error.message),
    };
    drop(console);
    if has_ended {
        let sessions = overview(&mut client).await?.sessions;
        let info = sessions.iter().find(|info| info.id == session);
        match info.map(|info| &info.state) {
            Some(SessionState::Failed { message }) => println!("The agent has ended:\n{message}"),
            _ => println!("The agent has ended."),
        }
    }
    println!("To come back: sente open {}", short(session));
    Ok(())
}

/// Returns whether the program has ended.
async fn run(terminal: Terminal, console: &mut Console) -> Result<bool> {
    let Terminal {
        mut output,
        mut input,
    } = terminal;
    let (sender, mut frames) = mpsc::channel(16);
    tokio::spawn(async move {
        while let Ok(Some(frame)) = FromTerminal::read(&mut output).await {
            if sender.send(frame).await.is_err() {
                return;
            }
        }
    });
    print(REPORT_FOCUS.as_bytes());
    input.write_all(&ToTerminal::Focus(true).encode()?).await?;
    let mut resized = raw::resized()?;
    loop {
        let typed = tokio::select! {
            frame = frames.recv() => match frame {
                Some(FromTerminal::Output(bytes)) => {
                    print(&with_focus_reports(&bytes));
                    let shown = ToTerminal::Shown(bytes.len() as u32);
                    input.write_all(&shown.encode()?).await?;
                    continue;
                }
                // Another window decides about the size. This one shows what fits.
                Some(FromTerminal::Size(_)) => continue,
                Some(FromTerminal::Ended) => return Ok(true),
                None => bail!("the daemon has ended, but the agent keeps running. Open it again"),
            },
            Some(()) = resized.recv() => {
                let size = ToTerminal::Size(raw::size()?);
                input.write_all(&size.encode()?).await?;
                continue;
            }
            typed = console.typed.recv() => match typed {
                Some(bytes) => console.keys.read(&bytes),
                None => return Ok(false),
            },
            () = sleep(ESCAPE_LIMIT), if console.keys.is_waiting() => console.keys.stop_waiting(),
        };
        for typed in typed {
            let frame = match typed {
                Typed::Input(bytes) => ToTerminal::Input(bytes),
                Typed::Focus(focused) => ToTerminal::Focus(focused),
                Typed::Leave => return Ok(false),
                Typed::Foreground(_) | Typed::Background(_) | Typed::Attributes => continue,
            };
            input.write_all(&frame.encode()?).await?;
        }
    }
}

/// Which window has the focus decides about the size, so a program cannot turn these reports off.
/// It only gets them if it has asked for them.
fn with_focus_reports(output: &[u8]) -> Vec<u8> {
    const OFF: &[u8] = b"\x1b[?1004l";
    let mut output = output.to_vec();
    while let Some(at) = output.windows(OFF.len()).position(|part| part == OFF) {
        output[at + OFF.len() - 1] = b'h';
    }
    output
}

fn print(bytes: &[u8]) {
    let mut output = std::io::stdout().lock();
    // A closed terminal ends the program in another way.
    output.write_all(bytes).ok();
    output.flush().ok();
}

#[cfg(unix)]
mod raw {
    use std::mem::zeroed;

    use anyhow::{Context, Result, ensure};
    use sente_core::api::TerminalSize;
    use tokio::signal::unix::{Signal, SignalKind, signal};

    /// Restores the terminal when dropped.
    pub struct Mode(libc::termios);

    impl Mode {
        pub fn enter() -> Result<Self> {
            // SAFETY: `termios` is plain data, and both calls only use it while they run.
            unsafe {
                let mut before: libc::termios = zeroed();
                ensure!(
                    libc::tcgetattr(libc::STDIN_FILENO, &raw mut before) == 0,
                    "could not read the settings of this terminal"
                );
                let mut raw = before;
                libc::cfmakeraw(&raw mut raw);
                ensure!(
                    libc::tcsetattr(libc::STDIN_FILENO, libc::TCSADRAIN, &raw const raw) == 0,
                    "could not change the settings of this terminal"
                );
                Ok(Self(before))
            }
        }
    }

    impl Drop for Mode {
        fn drop(&mut self) {
            // SAFETY: the settings came from `tcgetattr`.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw const self.0) };
        }
    }

    pub fn size() -> Result<TerminalSize> {
        // SAFETY: `winsize` is plain data that the call fills in.
        let size = unsafe {
            let mut size: libc::winsize = zeroed();
            let result = libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &raw mut size);
            ensure!(result == 0, "the size of this terminal is unknown");
            size
        };
        Ok(TerminalSize {
            columns: size.ws_col,
            rows: size.ws_row,
        })
    }

    pub fn resized() -> Result<Signal> {
        signal(SignalKind::window_change()).context("could not follow the size of this terminal")
    }
}

/// Follows in Phase 5, together with the daemon.
#[cfg(windows)]
mod raw {
    use anyhow::{Result, bail};
    use sente_core::api::TerminalSize;

    pub struct Mode;

    impl Mode {
        pub fn enter() -> Result<Self> {
            bail!("terminals do not work on Windows yet")
        }
    }

    pub fn size() -> Result<TerminalSize> {
        bail!("terminals do not work on Windows yet")
    }

    pub fn resized() -> Result<tokio::sync::mpsc::Receiver<()>> {
        bail!("terminals do not work on Windows yet")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_cannot_turn_focus_reports_off() {
        let output = with_focus_reports(b"a\x1b[?1004lb\x1b[?1004l");
        assert_eq!(output, b"a\x1b[?1004hb\x1b[?1004h");
        assert_eq!(with_focus_reports(b"\x1b[?1000l"), b"\x1b[?1000l");
    }
}
