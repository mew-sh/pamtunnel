use anyhow::Result;
use std::net::SocketAddr;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::session::SessionStore;
use shared::framing;
use shared::DataHandshake;

/// Try to bind a random port in [start, end] on 0.0.0.0.
/// Returns (TcpListener, port) on success.
pub async fn bind_random_port(start: u16, end: u16) -> Result<(TcpListener, u16)> {
    for _ in 0..256 {
        // Generate the random port in a local scope so ThreadRng is dropped
        // before the first .await, satisfying the Send requirement.
        let port: u16 = {
            use rand::Rng;
            rand::thread_rng().gen_range(start..=end)
        };
        let addr: SocketAddr = format!("0.0.0.0:{}", port).parse()?;
        if let Ok(listener) = TcpListener::bind(addr).await {
            return Ok((listener, port));
        }
    }
    anyhow::bail!(
        "could not bind a free port in {}–{} after 256 attempts",
        start,
        end
    )
}

/// Run a single PAM session:
///
/// 1. Wait for the gateway to connect to `gateway_listener` and present the token.
/// 2. Wait for the end-user (RDP/SSH client) to connect to `user_listener`.
/// 3. Proxy the two TCP streams bidirectionally until one side closes.
/// 4. Clean up the session from the store.
///
/// The entire session is bounded by a 120-second inactivity timeout.
pub async fn run_session_proxy(
    session_id: Uuid,
    token: String,
    user_listener: TcpListener,
    gateway_listener: TcpListener,
    mut shutdown_rx: mpsc::Receiver<()>,
    store: SessionStore,
) {
    const WAIT_TIMEOUT_SECS: u64 = 120;

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(WAIT_TIMEOUT_SECS),
        do_proxy(
            session_id,
            &token,
            user_listener,
            gateway_listener,
            &mut shutdown_rx,
        ),
    )
    .await;

    match outcome {
        Ok(()) => {}
        Err(_) => warn!(session = %session_id, "session timed out – cleaning up"),
    }

    store.remove(&session_id);
    info!(session = %session_id, "session removed");
}

async fn do_proxy(
    session_id: Uuid,
    token: &str,
    user_listener: TcpListener,
    gateway_listener: TcpListener,
    shutdown_rx: &mut mpsc::Receiver<()>,
) {
    debug!(session=%session_id,
        user_local_addr=?user_listener.local_addr(),
        gw_local_addr=?gateway_listener.local_addr(),
        "do_proxy: waiting for gateway and user concurrently"
    );

    // Accept the gateway data connection and the user connection CONCURRENTLY.
    // This avoids a race where the RDP client connects before the gateway is
    // ready, causing the user connection to be dropped.
    let gw_fut = accept_gateway(session_id, token, &gateway_listener);
    let user_fut = accept_user(session_id, &user_listener);

    let (gw_result, user_result) = tokio::select! {
        biased;
        _ = shutdown_rx.recv() => {
            info!(session=%session_id, "shutdown signal – aborting proxy");
            return;
        }
        pair = async { tokio::join!(gw_fut, user_fut) } => pair,
    };

    let mut gw_stream = match gw_result {
        Some(s) => s,
        None => {
            error!(session=%session_id, "gateway never connected – aborting session");
            return;
        }
    };
    let mut user_stream = match user_result {
        Some(s) => s,
        None => {
            error!(session=%session_id, "user never connected – aborting session");
            return;
        }
    };

    // ── Bidirectional proxy ───────────────────────────────────────────────────
    info!(session=%session_id, "PROXY START: bridging user ↔ gateway");
    match tokio::io::copy_bidirectional(&mut user_stream, &mut gw_stream).await {
        Ok((up, down)) => info!(session=%session_id, "proxy done: {up}B↑ {down}B↓"),
        Err(e) => warn!(session=%session_id, "proxy error: {e}"),
    }
    info!(session=%session_id, "PROXY END");
}

/// Accept exactly one authenticated connection from the gateway on `listener`.
/// Tries up to 10 connections before giving up.
async fn accept_gateway(
    session_id: Uuid,
    token: &str,
    listener: &TcpListener,
) -> Option<TcpStream> {
    for attempt in 1..=10 {
        match listener.accept().await {
            Ok((mut stream, peer)) => {
                debug!(session=%session_id, %peer, attempt, "gateway accept");
                match framing::recv_msg::<_, DataHandshake>(&mut stream).await {
                    Ok(hs) if hs.token == token => {
                        info!(session=%session_id, %peer, "gateway authenticated OK");
                        return Some(stream);
                    }
                    Ok(hs) => {
                        warn!(session=%session_id, %peer,
                            got_token=%hs.token, "gateway token mismatch – rejecting");
                    }
                    Err(e) => {
                        warn!(session=%session_id, %peer, "gateway handshake error: {e}");
                    }
                }
            }
            Err(e) => {
                error!(session=%session_id, "gateway listener accept error: {e}");
                return None;
            }
        }
    }
    error!(session=%session_id, "gateway never sent valid token after 10 attempts");
    None
}

/// Accept exactly one connection from the end-user on `listener`.
async fn accept_user(session_id: Uuid, listener: &TcpListener) -> Option<TcpStream> {
    match listener.accept().await {
        Ok((stream, peer)) => {
            info!(session=%session_id, %peer, "user connected to public port");
            Some(stream)
        }
        Err(e) => {
            error!(session=%session_id, "user listener accept error: {e}");
            None
        }
    }
}
