mod bot_handler;
mod config;
mod control;
mod files;
mod session;
mod tunnel;

use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::utils::command::BotCommands;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tracing::info;

use config::Config;
use control::{run_control_listener, GatewayTx};
use session::SessionStore;
use shared::TunnelKind;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialise structured logging from RUST_LOG env var (default: info).
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cfg = Arc::new(Config::from_env()?);
    info!(
        control_port = cfg.control_port,
        port_range = ?cfg.port_range_start..=cfg.port_range_end,
        vps_host = %cfg.vps_host,
        "VPS agent starting"
    );

    let store = SessionStore::new();
    let gateway_tx: GatewayTx = Arc::new(Mutex::new(None));

    // ── Start control listener (gateway connects here) ───────────────────────
    let control_listener =
        TcpListener::bind(format!("0.0.0.0:{}", cfg.control_port)).await?;
    info!(port = cfg.control_port, "control listener ready");

    {
        let store2 = store.clone();
        let gtx2 = gateway_tx.clone();
        tokio::spawn(run_control_listener(control_listener, store2, gtx2));
    }

    // ── Start Telegram bot ───────────────────────────────────────────────────
    let bot = Bot::new(cfg.telegram_token.clone());
    info!("Telegram bot starting");

    let cfg_bot = cfg.clone();
    let store_bot = store.clone();
    let gtx_bot = gateway_tx.clone();

    let handler = Update::filter_message().branch(
        dptree::entry()
            .filter_command::<Command>()
            .endpoint(move |bot: Bot, msg: Message, cmd: Command| {
                let cfg = cfg_bot.clone();
                let store = store_bot.clone();
                let gtx = gtx_bot.clone();
                async move {
                    if let Err(e) =
                        dispatch_command(bot, msg, cmd, cfg, store, gtx).await
                    {
                        tracing::error!("command handler error: {e:#}");
                    }
                    respond(())
                }
            }),
    );

    Dispatcher::builder(bot, handler)
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;

    Ok(())
}

#[derive(teloxide::utils::command::BotCommands, Clone)]
#[command(rename_rule = "lowercase")]
enum Command {
    #[command(description = "Start an RDP session to a LAN host: /rdp 192.168.1.23")]
    Rdp(String),
    #[command(description = "Start an SSH session to a LAN host: /ssh 192.168.1.22")]
    Ssh(String),
    #[command(description = "Show this help")]
    Help,
}

async fn dispatch_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    cfg: Arc<Config>,
    store: SessionStore,
    gateway_tx: GatewayTx,
) -> anyhow::Result<()> {
    match cmd {
        Command::Rdp(host) => {
            bot_handler::handle_tunnel_command(
                bot,
                msg,
                TunnelKind::Rdp,
                host.trim().to_string(),
                cfg,
                store,
                gateway_tx,
            )
            .await
        }
        Command::Ssh(host) => {
            bot_handler::handle_tunnel_command(
                bot,
                msg,
                TunnelKind::Ssh,
                host.trim().to_string(),
                cfg,
                store,
                gateway_tx,
            )
            .await
        }
        Command::Help => {
            bot.send_message(msg.chat.id, Command::descriptions().to_string())
                .await?;
            Ok(())
        }
    }
}
