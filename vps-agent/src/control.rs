use anyhow::Result;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use crate::session::SessionStore;
use shared::framing;
use shared::{ControlMessage, ControlReply};

/// A cloneable handle to the write-half of the gateway control connection.
/// `None` when the gateway is not connected.
pub type GatewayTx = Arc<Mutex<Option<tokio::net::tcp::OwnedWriteHalf>>>;

/// Accept and manage the single persistent gateway control connection.
/// Only one gateway is supported at a time; a new connection replaces the old one.
pub async fn run_control_listener(
    listener: TcpListener,
    store: SessionStore,
    gateway_tx: GatewayTx,
) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                info!(%peer, "gateway control connection established");
                let store2 = store.clone();
                let gtx = gateway_tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_gateway_control(stream, store2, gtx).await {
                        error!("gateway control error: {e:#}");
                    }
                });
            }
            Err(e) => {
                error!("control listener accept error: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
}

async fn handle_gateway_control(
    stream: TcpStream,
    store: SessionStore,
    gateway_tx: GatewayTx,
) -> Result<()> {
    let (mut reader, writer) = stream.into_split();

    // Register the writer so the bot can send OpenTunnel commands.
    {
        let mut guard = gateway_tx.lock().await;
        *guard = Some(writer);
    }

    loop {
        let reply: ControlReply = match framing::recv_msg(&mut reader).await {
            Ok(r) => r,
            Err(e) => {
                warn!("gateway control read error (disconnected?): {e}");
                let mut guard = gateway_tx.lock().await;
                *guard = None;
                return Ok(());
            }
        };

        match reply {
            ControlReply::TunnelReady { session_id } => {
                info!(session = %session_id, "gateway reports tunnel ready");
            }
            ControlReply::TunnelError { session_id, reason } => {
                warn!(session = %session_id, "gateway tunnel error: {reason}");
                if let Some(sess) = store.remove(&session_id) {
                    let _ = sess.shutdown_tx.try_send(());
                }
            }
            ControlReply::TunnelClosed { session_id } => {
                info!(session = %session_id, "gateway closed tunnel");
                if let Some(sess) = store.remove(&session_id) {
                    let _ = sess.shutdown_tx.try_send(());
                }
            }
            ControlReply::Pong => {
                // keep-alive acknowledged
            }
        }
    }
}

/// Send an OpenTunnel (or any ControlMessage) to the connected gateway.
pub async fn send_to_gateway(gateway_tx: &GatewayTx, msg: &ControlMessage) -> Result<()> {
    let mut guard = gateway_tx.lock().await;
    match guard.as_mut() {
        Some(writer) => {
            framing::send_msg(writer, msg).await?;
            Ok(())
        }
        None => anyhow::bail!("gateway is not connected"),
    }
}
