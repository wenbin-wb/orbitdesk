use std::net::IpAddr;

use crate::error::TransportError;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TcpTarget {
    host: String,
    port: u16,
}

impl TcpTarget {
    pub fn new(host: &str, port: u16) -> Result<Self, TransportError> {
        let host = normalize_host(host)?;
        if port == 0 {
            return Err(TransportError::InvalidTarget);
        }
        Ok(Self { host, port })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

pub(crate) fn normalize_host(value: &str) -> Result<String, TransportError> {
    let raw = value.trim();
    if raw.is_empty() || raw.len() > 255 {
        return Err(TransportError::InvalidTarget);
    }
    if let Some(inner) = raw
        .strip_prefix('[')
        .and_then(|item| item.strip_suffix(']'))
    {
        return inner
            .parse::<std::net::Ipv6Addr>()
            .map(|address| address.to_string())
            .map_err(|_| TransportError::InvalidTarget);
    }
    if let Ok(address) = raw.parse::<IpAddr>() {
        return Ok(address.to_string());
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || raw.split('.').any(str::is_empty)
        || !raw.bytes().any(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(TransportError::InvalidTarget);
    }
    Ok(raw.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_strict_but_allow_intranet_names() {
        assert_eq!(TcpTarget::new("grafana", 3000).unwrap().host(), "grafana");
        assert_eq!(
            TcpTarget::new("Service_Name.Internal", 8080)
                .unwrap()
                .authority(),
            "service_name.internal:8080"
        );
        assert_eq!(
            TcpTarget::new("[2001:db8::1]", 443).unwrap().authority(),
            "[2001:db8::1]:443"
        );
        assert_eq!(
            TcpTarget::new("127.0.0.1", 22).unwrap().authority(),
            "127.0.0.1:22"
        );

        for (host, port) in [
            ("", 22),
            ("host name", 22),
            ("host/evil", 22),
            ("user@host", 22),
            ("host", 0),
            ("a..b", 22),
        ] {
            assert_eq!(
                TcpTarget::new(host, port).unwrap_err(),
                TransportError::InvalidTarget
            );
        }
    }
}
