use std::sync::Arc;
use teloxide::{
    prelude::*,
    types::{InputFile, ParseMode},
};
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::config::Config;
use crate::control::{send_to_gateway, GatewayTx};
use crate::files::{default_target_port, generate_rdp_file, generate_ssh_message};
use crate::session::{Session, SessionStore};
use crate::tunnel::{bind_random_port, run_session_proxy};
use shared::{ControlMessage, TunnelKind};

/// Validate that a host string is a safe IPv4 address or RFC-1123 hostname.
/// Rejects anything that could be used for injection (spaces, shell chars, etc.).
fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    // Only allow alphanumeric, hyphens, and dots
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
        return false;
    }
    // Each label must be 1-63 chars and not start/end with a hyphen
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

/// Generate a 32-character hex one-time token using a CSPRNG.
fn make_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Handle a `/rdp <ip>` or `/ssh <ip>` Telegram command.
pub async fn handle_tunnel_command(
    bot: Bot,
    msg: Message,
    kind: TunnelKind,
    target_host: String,
    cfg: Arc<Config>,
    store: SessionStore,
    gateway_tx: GatewayTx,
) -> anyhow::Result<()> {
    let chat_id = msg.chat.id;

    // ── Authorization ────────────────────────────────────────────────────────
    let user_id: i64 = match msg.from() {
        Some(u) => u.id.0 as i64,
        None => {
            bot.send_message(chat_id, "Could not identify user.").await?;
            return Ok(());
        }
    };
    if !cfg.allowed_users.contains(&user_id) {
        bot.send_message(chat_id, "Unauthorized.").await?;
        return Ok(());
    }

    // ── Input validation ─────────────────────────────────────────────────────
    if !is_valid_host(&target_host) {
        bot.send_message(chat_id, "❌ Invalid host. Provide an IPv4 address or hostname (e.g. 192.168.1.23 or HOME-PC).")
            .await?;
        return Ok(());
    }

    let target_port = default_target_port(&kind);
    info!(?kind, %target_host, target_port, user_id, "new tunnel request");

    // ── Bind two random ports ────────────────────────────────────────────────
    // public_port  – end user connects here (RDP/SSH client)
    // data_port    – gateway connects here (internal, not advertised)
    let (user_listener, public_port) =
        match bind_random_port(cfg.port_range_start, cfg.port_range_end).await {
            Ok(r) => r,
            Err(e) => {
                error!("Failed to bind public port: {e:#}");
                bot.send_message(chat_id, "❌ Could not allocate a port. Please try again.").await?;
                return Ok(());
            }
        };

    let (gateway_listener, data_port) =
        match bind_random_port(cfg.port_range_start, cfg.port_range_end).await {
            Ok(r) if r.1 != public_port => r,
            // Extremely unlikely collision – just retry once.
            _ => match bind_random_port(cfg.port_range_start, cfg.port_range_end).await {
                Ok(r) => r,
                Err(e) => {
                    error!("Failed to bind data port: {e:#}");
                    bot.send_message(chat_id, "❌ Could not allocate a data port. Please try again.").await?;
                    return Ok(());
                }
            },
        };

    // ── Create session ───────────────────────────────────────────────────────
    let session_id = Uuid::new_v4();
    let token = make_token();
    let (shutdown_tx, shutdown_rx) = mpsc::channel::<()>(1);

    let session = Session {
        session_id,
        kind: kind.clone(),
        target_host: target_host.clone(),
        target_port,
        token: token.clone(),
        public_port,
        data_port,
        chat_id: chat_id.0,
        shutdown_tx,
    };
    store.insert(session);
    info!(
        session=%session_id,
        public_port,
        data_port,
        vps_host=%cfg.vps_host,
        %target_host,
        target_port,
        "session created – public_port=user RDP port, data_port=gateway connects here"
    );

    // ── Tell gateway to open the tunnel ─────────────────────────────────────
    let open_msg = ControlMessage::OpenTunnel {
        session_id,
        target_host: target_host.clone(),
        target_port,
        kind: kind.clone(),
        token: token.clone(),
        data_host: cfg.vps_host.clone(),
        data_port,
    };

    info!(session=%session_id, "sending OpenTunnel to gateway");
    if let Err(e) = send_to_gateway(&gateway_tx, &open_msg).await {
        warn!("Could not reach gateway: {e:#}");
        store.remove(&session_id);
        bot.send_message(
            chat_id,
            "❌ Gateway agent is not connected. Please start the gateway agent and try again.",
        )
        .await?;
        return Ok(());
    }

    // ── Deliver connection info to user ──────────────────────────────────────
    match kind {
        TunnelKind::Rdp => {
            let rdp_bytes = generate_rdp_file(&cfg.vps_host, public_port).into_bytes();
            let file_name = format!("session-{}.rdp", &session_id.to_string()[..8]);
            bot.send_message(
                chat_id,
                format!(
                    "✅ RDP tunnel ready on port **{}**\\.\n\nOpen the attached `.rdp` file to connect\\.\n\n⚠️ Single\\-use session\\.",
                    public_port
                ),
            )
            .parse_mode(ParseMode::MarkdownV2)
            .await?;
            bot.send_document(chat_id, InputFile::memory(rdp_bytes).file_name(file_name))
                .await?;
        }
        TunnelKind::Ssh => {
            let text = generate_ssh_message(&cfg.vps_host, public_port);
            bot.send_message(chat_id, text)
                .parse_mode(ParseMode::MarkdownV2)
                .await?;
        }
    }

    // ── Spawn proxy task ─────────────────────────────────────────────────────
    // Log panics that would otherwise be silently discarded.
    let store2 = store.clone();
    let handle = tokio::spawn(run_session_proxy(
        session_id,
        token,
        user_listener,
        gateway_listener,
        shutdown_rx,
        store2,
    ));
    tokio::spawn(async move {
        if let Err(e) = handle.await {
            error!(session=%session_id, "proxy task panicked: {e}");
        }
    });

    Ok(())
}
