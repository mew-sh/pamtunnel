mod config;
mod tunnel;

use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

use config::Config;
use shared::framing;
use shared::{ControlMessage, ControlReply};

/// Resolves when SIGINT (Ctrl+C) or SIGTERM is received.
async fn shutdown_signal() {
    let ctrl_c = async { tokio::signal::ctrl_c().await.ok() };

    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(
            tokio::signal::unix::SignalKind::terminate(),
        )
        .expect("failed to install SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = sigterm.recv() => {}
        }
    }

    #[cfg(not(unix))]
    ctrl_c.await;
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cfg = Arc::new(Config::from_env()?);
    info!(
        vps_host = %cfg.vps_host,
        control_port = cfg.control_port,
        "gateway agent starting"
    );

    // Reconnect loop – the gateway will keep reconnecting if the VPS agent
    // restarts or the connection drops.
    loop {
        tokio::select! {
            biased;
            _ = shutdown_signal() => {
                info!("shutdown signal received – exiting");
                return Ok(());
            }
            result = run_once(cfg.clone()) => {
                match result {
                    Ok(()) => info!("control connection closed – reconnecting in 5s"),
                    Err(e) => error!("control connection error: {e:#} – reconnecting in 5s"),
                }
            }
        }

        tokio::select! {
            biased;
            _ = shutdown_signal() => {
                info!("shutdown signal received during reconnect delay – exiting");
                return Ok(());
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
        }
    }
}

/// Establish one control connection to the VPS and process commands until
/// the connection is closed.
async fn run_once(cfg: Arc<Config>) -> anyhow::Result<()> {
    let vps_addr = format!("{}:{}", cfg.vps_host, cfg.control_port);
    info!(%vps_addr, "dialing VPS control port");
    let stream = TcpStream::connect(&vps_addr).await?;
    info!("control connection established");

    let (mut reader, mut writer) = stream.into_split();

    // Track all spawned data-tunnel tasks. When this control connection drops,
    // JoinSet::shutdown() aborts every task that is still in flight so we do
    // not accumulate orphaned tasks across reconnects.
    let mut tasks: JoinSet<()> = JoinSet::new();

    // Keepalive ticker.
    let keepalive_interval =
        std::time::Duration::from_secs(cfg.keepalive_secs);
    let mut ping_interval = tokio::time::interval(keepalive_interval);
    ping_interval.tick().await; // consume the immediate first tick

    let result = loop {
        tokio::select! {
            biased;

            result = framing::recv_msg::<_, ControlMessage>(&mut reader) => {
                let msg: ControlMessage = match result {
                    Ok(m) => m,
                    Err(e) => break Err(e),
                };
                match msg {
                    ControlMessage::OpenTunnel {
                        session_id,
                        target_host,
                        target_port,
                        kind: _,
                        token,
                        data_host,
                        data_port,
                    } => {
                        info!(
                            session=%session_id,
                            %target_host,
                            target_port,
                            data_port,
                            "received OpenTunnel"
                        );

                        // Acknowledge immediately so the VPS knows we got it.
                        if let Err(e) = framing::send_msg(
                            &mut writer,
                            &ControlReply::TunnelReady { session_id },
                        ).await {
                            break Err(e);
                        }

                        // Spawn the data tunnel, tracked so it is aborted if
                        // this control connection drops.
                        let cfg2 = cfg.clone();
                        tasks.spawn(async move {
                            tunnel::run_data_tunnel(
                                cfg2,
                                session_id,
                                token,
                                data_host,
                                data_port,
                                target_host,
                                target_port,
                            ).await;
                        });
                    }

                    ControlMessage::CloseTunnel { session_id } => {
                        info!(session=%session_id, "received CloseTunnel");
                        if let Err(e) = framing::send_msg(
                            &mut writer,
                            &ControlReply::TunnelClosed { session_id },
                        ).await {
                            break Err(e);
                        }
                    }

                    ControlMessage::Ping => {
                        if let Err(e) = framing::send_msg(&mut writer, &ControlReply::Pong).await {
                            break Err(e);
                        }
                    }
                }
            }

            // Reap finished tasks and log any panics.
            Some(res) = tasks.join_next() => {
                if let Err(e) = res {
                    warn!("data tunnel task panicked: {e}");
                }
            }

            _ = ping_interval.tick() => {
                if let Err(e) = framing::send_msg(&mut writer, &ControlReply::Pong).await {
                    break Err(e);
                }
            }

            _ = shutdown_signal() => {
                info!("shutdown signal received – closing control connection");
                tasks.shutdown().await;
                return Ok(());
            }
        }
    };

    // Abort all in-flight data tunnel tasks before returning so they do not
    // outlive this control connection.
    tasks.shutdown().await;
    result.map_err(Into::into)
}
