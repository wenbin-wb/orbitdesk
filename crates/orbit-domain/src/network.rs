use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::OrbitError;

const MAX_HOST_CHARS: usize = 255;
const MAX_USER_CHARS: usize = 128;
const MAX_PROXY_JUMP_CHARS: usize = 2048;
const MAX_PROXY_HOPS: usize = 5;

pub fn normalize_host(value: &str) -> Result<String, OrbitError> {
    let host = value.trim();
    if host.is_empty() || host.chars().count() > MAX_HOST_CHARS {
        return Err(OrbitError::invalid_argument("主机地址格式无效"));
    }

    if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|item| item.strip_suffix(']'))
    {
        if is_ipv6_like(inner) {
            return Ok(inner.to_ascii_lowercase());
        }
        return Err(OrbitError::invalid_argument("主机地址格式无效"));
    }

    let valid = is_domain_name(host) || is_dotted_numeric(host) || is_ipv6_like(host);
    if !valid {
        return Err(OrbitError::invalid_argument("主机地址格式无效"));
    }
    Ok(host.to_ascii_lowercase())
}

pub fn normalize_port(value: u32) -> Result<u16, OrbitError> {
    if value == 0 || value > u32::from(u16::MAX) {
        return Err(OrbitError::invalid_argument("端口必须是 1-65535 的整数"));
    }
    u16::try_from(value).map_err(|_| OrbitError::invalid_argument("端口必须是 1-65535 的整数"))
}

pub fn normalize_user(value: &str) -> Result<String, OrbitError> {
    let user = value.trim();
    let valid = !user.is_empty()
        && user.chars().count() <= MAX_USER_CHARS
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'+' | b'-'));
    if !valid {
        return Err(OrbitError::invalid_argument("用户名格式无效"));
    }
    Ok(user.to_owned())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProxyJump(String);

impl ProxyJump {
    pub fn parse(value: &str) -> Result<Self, OrbitError> {
        let raw = value.trim();
        if raw.is_empty() {
            return Ok(Self::default());
        }
        if raw.chars().count() > MAX_PROXY_JUMP_CHARS
            || raw
                .chars()
                .any(|character| character <= '\u{20}' || character == '\u{7f}')
        {
            return Err(OrbitError::invalid_argument(
                "跳板机地址包含非法空白或控制字符",
            ));
        }

        let hops = raw.split(',').collect::<Vec<_>>();
        if hops.len() > MAX_PROXY_HOPS {
            return Err(OrbitError::invalid_argument("跳板机链最多支持 5 级"));
        }

        let normalized = hops
            .into_iter()
            .map(normalize_hop)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self(normalized.join(",")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for ProxyJump {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for ProxyJump {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

fn normalize_hop(raw_hop: &str) -> Result<String, OrbitError> {
    let hop = raw_hop.trim();
    if hop.is_empty() || hop.starts_with('-') {
        return Err(OrbitError::invalid_argument("跳板机地址格式无效"));
    }

    let (user, target) = match hop.split_once('@') {
        Some((user, target)) => {
            if target.contains('@') {
                return Err(OrbitError::invalid_argument(
                    "跳板机地址只能包含一个用户分隔符 @",
                ));
            }
            (Some(normalize_user(user)?), target)
        }
        None => (None, hop),
    };

    if target.is_empty() || target.starts_with('-') {
        return Err(OrbitError::invalid_argument("跳板机地址格式无效"));
    }

    let (host, port) = parse_host_port(target)?;
    let rendered_host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let rendered_port = port.map(|value| format!(":{value}")).unwrap_or_default();
    Ok(format!(
        "{}{rendered_host}{rendered_port}",
        user.map(|value| format!("{value}@")).unwrap_or_default()
    ))
}

fn parse_host_port(target: &str) -> Result<(String, Option<u16>), OrbitError> {
    if let Some(rest) = target.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| OrbitError::invalid_argument("跳板机 IPv6 地址格式无效"))?;
        let host = normalize_host(&format!("[{host}]"))?;
        let port = if tail.is_empty() {
            None
        } else {
            let port_text = tail
                .strip_prefix(':')
                .ok_or_else(|| OrbitError::invalid_argument("跳板机 IPv6 地址格式无效"))?;
            Some(parse_port_text(port_text)?)
        };
        return Ok((host, port));
    }

    match target.matches(':').count() {
        0 => Ok((normalize_host(target)?, None)),
        1 => {
            let (host, port) = target
                .split_once(':')
                .ok_or_else(|| OrbitError::invalid_argument("跳板机地址格式无效"))?;
            Ok((normalize_host(host)?, Some(parse_port_text(port)?)))
        }
        _ => Ok((normalize_host(target)?, None)),
    }
}

fn parse_port_text(value: &str) -> Result<u16, OrbitError> {
    let port = value
        .parse::<u32>()
        .map_err(|_| OrbitError::invalid_argument("端口必须是 1-65535 的整数"))?;
    normalize_port(port)
}

fn is_dotted_numeric(host: &str) -> bool {
    let labels = host.split('.').collect::<Vec<_>>();
    labels.len() == 4
        && labels
            .iter()
            .all(|label| !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_ipv6_like(host: &str) -> bool {
    !host.is_empty()
        && host.contains(':')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.'))
}

fn is_domain_name(host: &str) -> bool {
    host.split('.').all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_user_validation_rejects_option_injection() {
        assert_eq!(normalize_host("Example.COM").expect("host"), "example.com");
        assert_eq!(
            normalize_host("[2001:db8::1]").expect("ipv6"),
            "2001:db8::1"
        );
        assert_eq!(normalize_port(65_535).expect("port"), 65_535);
        assert_eq!(normalize_user("ops-user_1").expect("user"), "ops-user_1");

        for host in ["", "host;rm -rf /", "host name", "-oProxyCommand=touch"] {
            assert_eq!(
                normalize_host(host).expect_err("invalid host").code,
                crate::ErrorCode::InvalidArgument
            );
        }
        for port in [0, 70_000] {
            assert_eq!(
                normalize_port(port).expect_err("invalid port").code,
                crate::ErrorCode::InvalidArgument
            );
        }
        assert_eq!(
            normalize_user("root;id").expect_err("invalid user").code,
            crate::ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn proxy_jump_chains_are_normalized_and_bounded() {
        assert_eq!(
            ProxyJump::parse(" ops@jump.example:2222 ")
                .expect("single hop")
                .as_str(),
            "ops@jump.example:2222"
        );
        assert_eq!(
            ProxyJump::parse("ops@[2001:db8::5]:2200,bob@jump.example")
                .expect("chain")
                .as_str(),
            "ops@[2001:db8::5]:2200,bob@jump.example"
        );
        assert!(ProxyJump::parse("  ").expect("empty").is_empty());

        for invalid in [
            "jump.example bad",
            "-oProxyCommand=touch",
            "user@host@duplicate",
            "ops@:2222",
            "ops@host:0",
            "a,b,c,d,e,f",
        ] {
            assert_eq!(
                ProxyJump::parse(invalid).expect_err("invalid jump").code,
                crate::ErrorCode::InvalidArgument,
                "{invalid}"
            );
        }
    }
}
