use shared::TunnelKind;

/// Build the content of a Windows `.rdp` file.
/// NLA/CredSSP is enabled (required by most Windows machines) but certificate
/// verification is set to "warn only" level 0 so the self-signed LAN cert
/// does not block the connection with an interactive prompt.
pub fn generate_rdp_file(vps_host: &str, port: u16) -> String {
    format!(
        "full address:s:{host}:{port}\r\n\
         prompt for credentials:i:1\r\n\
         authentication level:i:0\r\n\
         enablecredsspsupport:i:1\r\n\
         negotiate security layer:i:1\r\n\
         redirectclipboard:i:1\r\n\
         redirectprinters:i:0\r\n\
         auto connect:i:1\r\n",
        host = vps_host,
        port = port,
    )
}

/// Build the Markdown message shown to the user for an SSH session.
pub fn generate_ssh_message(vps_host: &str, port: u16) -> String {
    format!(
        "SSH tunnel is ready on port **{port}**\\.\n\nConnect with:\n\n\
         ```\nssh \\-p {port} <username>@{host}\n```\n\n\
         ⚠️ This session is *single\\-use* and will close after you disconnect\\.",
        port = port,
        host = vps_host,
    )
}

/// The default target port for each tunnel kind.
pub fn default_target_port(kind: &TunnelKind) -> u16 {
    match kind {
        TunnelKind::Rdp => 3389,
        TunnelKind::Ssh => 22,
    }
}
