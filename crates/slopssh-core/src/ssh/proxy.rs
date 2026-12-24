//! HTTP CONNECT and SOCKS5 proxy support for SSH connections.

use base64::Engine;
use tokio::net::TcpStream;

/// Supported proxy protocol types.
#[derive(Debug, Clone, PartialEq)]
pub enum ProxyType {
    /// No proxy in use.
    None,
    /// HTTP CONNECT proxy.
    Http,
    /// SOCKS5 proxy.
    Socks5,
}

/// Configuration for connecting through a proxy server.
#[derive(Clone)]
pub struct ProxyConfig {
    /// The proxy protocol to use.
    pub proxy_type: ProxyType,
    /// Proxy server hostname.
    pub host: String,
    /// Proxy server port.
    pub port: u16,
    /// Optional username for proxy authentication.
    pub username: Option<String>,
    /// Optional password for proxy authentication.
    pub password: Option<String>,
}

impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProxyConfig")
            .field("proxy_type", &self.proxy_type)
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// Establishes a TCP connection to the target through the given proxy.
pub async fn connect_via_proxy(
    target_host: &str,
    target_port: u16,
    proxy: &ProxyConfig,
) -> Result<TcpStream, std::io::Error> {
    if target_host.is_empty()
        || target_host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid SSH target hostname",
        ));
    }
    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port)).await?;

    match proxy.proxy_type {
        ProxyType::None => {}
        ProxyType::Http => connect_http_proxy(&mut stream, target_host, target_port, proxy).await?,
        ProxyType::Socks5 => {
            connect_socks5_proxy(&mut stream, target_host, target_port, proxy).await?
        }
    }
    Ok(stream)
}

/// Performs the HTTP CONNECT handshake, optionally with Basic auth.
async fn connect_http_proxy(
    stream: &mut TcpStream,
    target_host: &str,
    target_port: u16,
    proxy: &ProxyConfig,
) -> Result<(), std::io::Error> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");

    if let (Some(user), Some(pass)) = (&proxy.username, &proxy.password) {
        let credentials =
            base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", user, pass));
        request.push_str(&format!("Proxy-Authorization: Basic {}\r\n", credentials));
    }

    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;

    // Consume only the proxy header. The SSH banner may arrive in the same packet.
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() >= 8192 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP proxy header is too large",
            ));
        }
        response.push(stream.read_u8().await?);
    }

    let status_line = response
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let mut fields = status_line.split(|byte| byte.is_ascii_whitespace());
    let version = fields.next().unwrap_or_default();
    let status = fields.find(|field| !field.is_empty()).unwrap_or_default();
    if matches!(version, b"HTTP/1.0" | b"HTTP/1.1")
        && status.len() == 3
        && status[0] == b'2'
        && status.iter().all(u8::is_ascii_digit)
    {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "HTTP proxy rejected the tunnel",
        ))
    }
}

/// Performs the SOCKS5 handshake including optional username/password auth.
async fn connect_socks5_proxy(
    stream: &mut TcpStream,
    target_host: &str,
    target_port: u16,
    proxy: &ProxyConfig,
) -> Result<(), std::io::Error> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let auth_method = if proxy.username.is_some() {
        0x02u8
    } else {
        0x00u8
    };

    stream.write_all(&[0x05, 0x01, auth_method]).await?;

    let mut buf = [0u8; 2];
    stream.read_exact(&mut buf).await?;

    if buf != [0x05, auth_method] {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The SOCKS5 proxy did not accept the requested authentication method",
        ));
    }

    if auth_method == 0x02 {
        let user = proxy.username.as_deref().unwrap_or_default().as_bytes();
        let password = proxy.password.as_deref().unwrap_or_default().as_bytes();
        if !(1..=255).contains(&user.len()) || !(1..=255).contains(&password.len()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid SOCKS5 credential length",
            ));
        }
        let mut auth_req = vec![0x01, user.len() as u8];
        auth_req.extend_from_slice(user);
        auth_req.push(password.len() as u8);
        auth_req.extend_from_slice(password);
        stream.write_all(&auth_req).await?;

        let mut auth_resp = [0u8; 2];
        stream.read_exact(&mut auth_resp).await?;
        if auth_resp != [0x01, 0x00] {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "SOCKS5 authentication failed",
            ));
        }
    }

    if target_host.len() > u8::MAX as usize {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "SOCKS5 target hostname is too long",
        ));
    }
    let host_bytes = target_host.as_bytes();
    let mut connect_req = vec![0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8];
    connect_req.extend_from_slice(host_bytes);
    connect_req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&connect_req).await?;

    let mut resp = [0u8; 4];
    stream.read_exact(&mut resp).await?;

    if resp[0] != 0x05 || resp[1] != 0x00 || resp[2] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "SOCKS5 proxy rejected the tunnel",
        ));
    }

    let bound_length = match resp[3] {
        0x01 => 4,
        0x03 => usize::from(stream.read_u8().await?),
        0x04 => 16,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid SOCKS5 bound address",
            ));
        }
    };
    let mut bound = vec![0; bound_length + 2];
    stream.read_exact(&mut bound).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proxy_type_equality() {
        assert_eq!(ProxyType::None, ProxyType::None);
        assert_eq!(ProxyType::Http, ProxyType::Http);
        assert_eq!(ProxyType::Socks5, ProxyType::Socks5);
        assert_ne!(ProxyType::None, ProxyType::Http);
        assert_ne!(ProxyType::Http, ProxyType::Socks5);
    }

    #[test]
    fn test_proxy_type_debug() {
        assert_eq!(format!("{:?}", ProxyType::None), "None");
        assert_eq!(format!("{:?}", ProxyType::Http), "Http");
        assert_eq!(format!("{:?}", ProxyType::Socks5), "Socks5");
    }

    #[test]
    fn test_proxy_config_fields() {
        let config = ProxyConfig {
            proxy_type: ProxyType::Http,
            host: "proxy.example.com".to_string(),
            port: 3128,
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
        };
        assert_eq!(config.proxy_type, ProxyType::Http);
        assert_eq!(config.host, "proxy.example.com");
        assert_eq!(config.port, 3128);
        assert_eq!(config.username.as_deref(), Some("user"));
        assert_eq!(config.password.as_deref(), Some("pass"));
    }

    #[test]
    fn test_proxy_config_no_auth() {
        let config = ProxyConfig {
            proxy_type: ProxyType::Socks5,
            host: "socks.example.com".to_string(),
            port: 1080,
            username: None,
            password: None,
        };
        assert!(config.username.is_none());
        assert!(config.password.is_none());
    }

    #[test]
    fn test_proxy_config_fields_match() {
        let config = ProxyConfig {
            proxy_type: ProxyType::Http,
            host: "proxy.example.com".to_string(),
            port: 3128,
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
        };
        let config2 = ProxyConfig {
            proxy_type: ProxyType::Http,
            host: "proxy.example.com".to_string(),
            port: 3128,
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
        };
        assert_eq!(config.host, config2.host);
        assert_eq!(config.port, config2.port);
    }
}
