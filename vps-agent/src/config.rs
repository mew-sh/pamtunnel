use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    /// Telegram bot token from @BotFather.
    pub telegram_token: String,
    /// Telegram user IDs allowed to use the bot (comma-separated).
    pub allowed_users: Vec<i64>,
    /// Port the VPS agent listens on for the persistent gateway control connection.
    pub control_port: u16,
    /// Public hostname or IP of the VPS (embedded in generated .rdp / SSH files).
    pub vps_host: String,
    /// Inclusive lower bound of the ephemeral port range.
    pub port_range_start: u16,
    /// Inclusive upper bound of the ephemeral port range.
    pub port_range_end: u16,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        // Helper: read an env var and strip any surrounding whitespace / carriage
        // returns (handles files with Windows CRLF line endings).
        fn var(key: &str) -> Result<String, std::env::VarError> {
            env::var(key).map(|v| v.trim().to_string())
        }
        fn var_or(key: &str, default: &str) -> String {
            env::var(key).map(|v| v.trim().to_string()).unwrap_or_else(|_| default.to_string())
        }

        let telegram_token = var("TELEGRAM_TOKEN")
            .map_err(|_| anyhow::anyhow!("TELEGRAM_TOKEN not set"))?;

        let vps_host = var("VPS_HOST")
            .map_err(|_| anyhow::anyhow!("VPS_HOST not set (public IP or hostname of VPS)"))?;

        let allowed_users: Vec<i64> = var("ALLOWED_USERS")
            .map_err(|_| anyhow::anyhow!("ALLOWED_USERS not set (comma-separated Telegram user IDs)"))?
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<i64>()
                    .map_err(|e| anyhow::anyhow!("invalid user id '{}': {}", s, e))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let control_port: u16 = var_or("CONTROL_PORT", "9000")
            .parse()
            .map_err(|_| anyhow::anyhow!("CONTROL_PORT must be a valid port number"))?;

        let port_range_start: u16 = var_or("PORT_RANGE_START", "20000")
            .parse()
            .map_err(|_| anyhow::anyhow!("PORT_RANGE_START must be a valid number"))?;

        let port_range_end: u16 = var_or("PORT_RANGE_END", "30000")
            .parse()
            .map_err(|_| anyhow::anyhow!("PORT_RANGE_END must be a valid number"))?;

        anyhow::ensure!(
            port_range_end > port_range_start,
            "PORT_RANGE_END must be greater than PORT_RANGE_START"
        );

        Ok(Self {
            telegram_token,
            allowed_users,
            control_port,
            vps_host,
            port_range_start,
            port_range_end,
        })
    }
}
