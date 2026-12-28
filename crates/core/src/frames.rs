//! What a connection carries once [`Request::AttachTerminal`](crate::api::Request::AttachTerminal)
//! has been accepted.
//!
//! Every frame is `[kind u8][length u32, little endian][payload]`.

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::api::{Colors, TerminalSize};

/// A client that sends more at once is disconnected.
const PAYLOAD_LIMIT: usize = 16 * 1024 * 1024;

/// From the daemon to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromTerminal {
    /// Bytes to show. The first ones draw the current picture.
    Output(Vec<u8>),
    /// Applies to all output after it, which starts with a new picture.
    Size(TerminalSize),
    /// The program has ended. Nothing follows.
    Ended,
}

/// From the client to the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToTerminal {
    /// What the user typed or pasted.
    Input(Vec<u8>),
    /// The size of this client's window. The client that was used last decides.
    Size(TerminalSize),
    Focus(bool),
    Colors(Colors),
    /// This many bytes of output have been shown. Without this, the output stops after a while.
    Shown(u32),
}

impl FromTerminal {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Output(bytes) => frame(0, bytes),
            Self::Size(size) => frame(1, &encode_size(*size)),
            Self::Ended => frame(2, &[]),
        }
    }

    /// Returns `None` at the end of the stream. Not safe to cancel.
    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<Self>> {
        let Some((kind, payload)) = read_frame(stream).await? else {
            return Ok(None);
        };
        Ok(Some(match kind {
            0 => Self::Output(payload),
            1 => Self::Size(decode_size(&payload)?),
            2 => Self::Ended,
            kind => anyhow::bail!("unknown kind of frame: {kind}"),
        }))
    }
}

impl ToTerminal {
    pub fn encode(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Input(bytes) => frame(0, bytes),
            Self::Size(size) => frame(1, &encode_size(*size)),
            Self::Focus(focused) => frame(2, &[u8::from(*focused)]),
            Self::Colors(colors) => frame(3, &serde_json::to_vec(colors)?),
            Self::Shown(bytes) => frame(4, &bytes.to_le_bytes()),
        })
    }

    /// Returns `None` at the end of the stream. Not safe to cancel.
    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<Self>> {
        let Some((kind, payload)) = read_frame(stream).await? else {
            return Ok(None);
        };
        Ok(Some(match kind {
            0 => Self::Input(payload),
            1 => Self::Size(decode_size(&payload)?),
            2 => Self::Focus(payload == [1]),
            3 => Self::Colors(serde_json::from_slice(&payload)?),
            4 => Self::Shown(u32::from_le_bytes(
                payload.as_slice().try_into().context("not a number")?,
            )),
            kind => anyhow::bail!("unknown kind of frame: {kind}"),
        }))
    }
}

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 5);
    frame.push(kind);
    frame.extend((payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

async fn read_frame(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<(u8, Vec<u8>)>> {
    let Ok(kind) = stream.read_u8().await else {
        return Ok(None);
    };
    let length = stream.read_u32_le().await? as usize;
    ensure!(length <= PAYLOAD_LIMIT, "a frame of {length} bytes");
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await?;
    Ok(Some((kind, payload)))
}

fn encode_size(size: TerminalSize) -> [u8; 4] {
    let [a, b] = size.columns.to_le_bytes();
    let [c, d] = size.rows.to_le_bytes();
    [a, b, c, d]
}

fn decode_size(payload: &[u8]) -> Result<TerminalSize> {
    let [a, b, c, d] = payload.try_into().context("not a size")?;
    Ok(TerminalSize {
        columns: u16::from_le_bytes([a, b]),
        rows: u16::from_le_bytes([c, d]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: TerminalSize = TerminalSize {
        columns: 300,
        rows: 40,
    };

    #[tokio::test]
    async fn every_frame_arrives_as_it_was_sent() {
        let sent = [
            FromTerminal::Size(SIZE),
            FromTerminal::Output(b"\x1b[2J\0\xff".to_vec()),
            FromTerminal::Output(Vec::new()),
            FromTerminal::Ended,
        ];
        let bytes: Vec<u8> = sent.iter().flat_map(FromTerminal::encode).collect();
        let mut stream = bytes.as_slice();
        for frame in sent {
            assert_eq!(FromTerminal::read(&mut stream).await.unwrap(), Some(frame));
        }
        assert_eq!(FromTerminal::read(&mut stream).await.unwrap(), None);

        let sent = [
            ToTerminal::Input("é\r".into()),
            ToTerminal::Size(SIZE),
            ToTerminal::Focus(true),
            ToTerminal::Focus(false),
            ToTerminal::Colors(Colors {
                foreground: "#111111".to_owned(),
                background: "#ffffff".to_owned(),
            }),
            ToTerminal::Shown(70_000),
        ];
        let bytes: Vec<u8> = sent.iter().flat_map(|f| f.encode().unwrap()).collect();
        let mut stream = bytes.as_slice();
        for frame in sent {
            assert_eq!(ToTerminal::read(&mut stream).await.unwrap(), Some(frame));
        }
    }

    #[tokio::test]
    async fn a_broken_stream_is_an_error() {
        let cut_off = &FromTerminal::Output(b"abc".to_vec()).encode()[..6];
        assert!(FromTerminal::read(&mut &cut_off[..]).await.is_err());
        // Must not reserve the memory it asks for.
        let huge = [0, 0xff, 0xff, 0xff, 0xff];
        assert!(ToTerminal::read(&mut huge.as_slice()).await.is_err());
        assert!(ToTerminal::read(&mut &frame(9, &[])[..]).await.is_err());
        assert!(ToTerminal::read(&mut &frame(1, &[1])[..]).await.is_err());
    }
}
