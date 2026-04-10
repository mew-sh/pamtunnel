use anyhow::Result;
use std::sync::Arc;
use tokio::net::TcpStream;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::config::Config;
use shared::framing;
use shared::DataHandshake;

/// Connect to the VPS data port, authenticate with the one-time token,
/// connect to the local target, then proxy bidirectionally.
pub async fn run_data_tunnel(
    cfg: Arc<Config>,
    session_id: Uuid,
    token: String,
    data_host: String,
    data_port: u16,
    target_host: String,
    target_port: u16,
) {
    if let Err(e) = do_data_tunnel(
        cfg,
        session_id,
        token,
        data_host,
        data_port,
        target_host,
        target_port,
    )
    .await
    {
        error!(session=%session_id, "data tunnel error: {e:#}");
    }
}

async fn do_data_tunnel(
    _cfg: Arc<Config>,
    session_id: Uuid,
    token: String,
    data_host: String,
    data_port: u16,
    target_host: String,
    target_port: u16,
) -> Result<()> {
    // ── 1. Connect to VPS data port ─────────────────────────────────────────
    let vps_addr = format!("{}:{}", data_host, data_port);
    info!(session=%session_id, %vps_addr, "STEP 1: connecting to VPS data port");
    let mut vps_stream = TcpStream::connect(&vps_addr).await
        .map_err(|e| { error!(session=%session_id, %vps_addr, "FAILED to connect to VPS data port: {e}"); e })?;
    info!(session=%session_id, "STEP 1 OK: connected to VPS data port");

    // ── 2. Send one-time token ──────────────────────────────────────────────
    debug!(session=%session_id, "STEP 2: sending token handshake");
    framing::send_msg(&mut vps_stream, &DataHandshake { token }).await
        .map_err(|e| { error!(session=%session_id, "FAILED to send token: {e}"); e })?;
    info!(session=%session_id, "STEP 2 OK: token sent");

    // ── 3. Connect to local target ──────────────────────────────────────────
    let target_addr = format!("{}:{}", target_host, target_port);
    info!(session=%session_id, %target_addr, "STEP 3: connecting to local target");
    let mut target_stream = TcpStream::connect(&target_addr).await
        .map_err(|e| { error!(session=%session_id, %target_addr, "FAILED to connect to local target: {e}"); e })?;
    info!(session=%session_id, "STEP 3 OK: connected to local target");

    // ── 4. Bidirectional proxy ──────────────────────────────────────────────
    info!(session=%session_id, "STEP 4: PROXY START gateway ↔ local target");
    match tokio::io::copy_bidirectional(&mut vps_stream, &mut target_stream).await {
        Ok((up, down)) => info!(session=%session_id, "STEP 4 OK: proxy done {up}B↑ {down}B↓"),
        Err(e) => warn!(session=%session_id, "proxy error: {e}"),
    }
    info!(session=%session_id, "STEP 4: PROXY END");

    Ok(())
}
