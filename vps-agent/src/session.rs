use dashmap::DashMap;
use std::sync::Arc;
use tokio::sync::mpsc;
use uuid::Uuid;

use shared::TunnelKind;

/// All state for a live PAM session.
#[derive(Debug)]
#[allow(dead_code)]
pub struct Session {
    pub session_id: Uuid,
    pub kind: TunnelKind,
    pub target_host: String,
    pub target_port: u16,
    /// One-time token the gateway must present on its data connection.
    pub token: String,
    /// Public port (user dials this to reach the target).
    pub public_port: u16,
    /// Ephemeral data port (gateway dials this).
    pub data_port: u16,
    /// Telegram chat id that requested the session.
    pub chat_id: i64,
    /// Channel to signal the proxy task to shut down.
    pub shutdown_tx: mpsc::Sender<()>,
}

#[derive(Clone, Default)]
pub struct SessionStore(Arc<DashMap<Uuid, Session>>);

impl SessionStore {
    pub fn new() -> Self {
        Self(Arc::new(DashMap::new()))
    }

    pub fn insert(&self, session: Session) {
        self.0.insert(session.session_id, session);
    }

    pub fn remove(&self, id: &Uuid) -> Option<Session> {
        self.0.remove(id).map(|(_, v)| v)
    }
}
