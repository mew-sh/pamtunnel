use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    /// Hostname or IP of the VPS agent.
    pub vps_host: String,
    /// Port the VPS control listener is on.
    pub control_port: u16,
    /// How often to send Ping keepalives (seconds).
    pub keepalive_secs: u64,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        fn var(key: &str) -> Result<String, std::env::VarError> {
            env::var(key).map(|v| v.trim().to_string())
        }
        fn var_or(key: &str, default: &str) -> String {
            env::var(key).map(|v| v.trim().to_string()).unwrap_or_else(|_| default.to_string())
        }

        let vps_host = var("VPS_HOST")
            .map_err(|_| anyhow::anyhow!("VPS_HOST not set (hostname or IP of VPS agent)"))?;

        let control_port: u16 = var_or("CONTROL_PORT", "9000")
            .parse()
            .map_err(|_| anyhow::anyhow!("CONTROL_PORT must be a valid port number"))?;

        let keepalive_secs: u64 = var_or("KEEPALIVE_SECS", "30")
            .parse()
            .map_err(|_| anyhow::anyhow!("KEEPALIVE_SECS must be a positive integer"))?;

        Ok(Self {
            vps_host,
            control_port,
            keepalive_secs,
        })
    }
}
