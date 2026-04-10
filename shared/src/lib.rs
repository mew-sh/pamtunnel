use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The type of tunnel/service being forwarded.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TunnelKind {
    Rdp,
    Ssh,
}

/// Messages sent from VPS agent → gateway agent over the control channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ControlMessage {
    /// VPS asks gateway to open a tunnel.
    ///
    /// - `session_id`  – unique ID for this session
    /// - `target_host` – LAN IP of the target machine (e.g. "192.168.1.23")
    /// - `target_port` – port on the target (3389 = RDP, 22 = SSH)
    /// - `kind`        – type of tunnel
    /// - `token`       – one-time token the gateway must present on its data connection
    /// - `data_host`   – VPS hostname the gateway should dial for the data connection
    /// - `data_port`   – VPS port the gateway should dial for the data connection
    OpenTunnel {
        session_id: Uuid,
        target_host: String,
        target_port: u16,
        kind: TunnelKind,
        token: String,
        data_host: String,
        data_port: u16,
    },
    /// VPS tells gateway to close a previously opened tunnel.
    CloseTunnel { session_id: Uuid },
    /// Keep-alive ping.
    Ping,
}

/// Messages sent from gateway agent → VPS agent over the control channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ControlReply {
    /// Tunnel is ready; data connections may now arrive.
    TunnelReady { session_id: Uuid },
    /// Tunnel could not be established.
    TunnelError { session_id: Uuid, reason: String },
    /// Acknowledge close.
    TunnelClosed { session_id: Uuid },
    /// Keep-alive pong.
    Pong,
}

/// The first message a data connection sends to the VPS listener
/// so the VPS can route it to the correct gateway data connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataHandshake {
    /// The one-time token issued by the VPS for this session.
    pub token: String,
}

/// Framing helpers – length-prefixed (4-byte big-endian) bincode messages.
pub mod framing {
    use anyhow::{Context, Result};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub async fn send_msg<W, T>(writer: &mut W, msg: &T) -> Result<()>
    where
        W: AsyncWriteExt + Unpin,
        T: serde::Serialize,
    {
        let payload = bincode::serialize(msg).context("serialize")?;
        let len = payload.len() as u32;
        writer.write_all(&len.to_be_bytes()).await.context("write len")?;
        writer.write_all(&payload).await.context("write payload")?;
        writer.flush().await.context("flush")?;
        Ok(())
    }

    pub async fn recv_msg<R, T>(reader: &mut R) -> Result<T>
    where
        R: AsyncReadExt + Unpin,
        T: serde::de::DeserializeOwned,
    {
        let mut len_buf = [0u8; 4];
        reader.read_exact(&mut len_buf).await.context("read len")?;
        let len = u32::from_be_bytes(len_buf) as usize;
        // Guard against absurdly large frames (16 MiB limit).
        if len > 16 * 1024 * 1024 {
            anyhow::bail!("frame too large: {len}");
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await.context("read payload")?;
        let msg = bincode::deserialize(&buf).context("deserialize")?;
        Ok(msg)
    }
}
