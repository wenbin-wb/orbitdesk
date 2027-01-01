use std::path::Path;
use std::time::Duration;

use orbit_domain::Machine;
use orbit_transport::{DirectTcpIpConnector, SshConnection};
use tokio_util::sync::CancellationToken;

use crate::browser::build_ssh_config;
use crate::error::RuntimeError;

const INVENTORY_SCRIPT: &str = r#"printf 'HOST=%s\n' "$(hostname 2>/dev/null || uname -n)"
printf 'OS=%s\n' "$(. /etc/os-release 2>/dev/null && printf '%s' "$PRETTY_NAME" || uname -s)"
printf 'KERNEL=%s\n' "$(uname -sr 2>/dev/null)"
printf 'ARCH=%s\n' "$(uname -m 2>/dev/null)"
printf 'CORES=%s\n' "$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null)"
printf 'UPTIME=%s\n' "$(cut -d. -f1 /proc/uptime 2>/dev/null)"
printf 'LOAD=%s\n' "$(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null)"
printf 'MEMTOTAL=%s\n' "$(awk '/^MemTotal:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'MEMAVAILABLE=%s\n' "$(awk '/^MemAvailable:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'DISKTOTAL=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $2}')"
printf 'DISKUSED=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $3}')"
printf 'IPS=%s\n' "$(hostname -I 2>/dev/null | tr -s ' ' ',')"
printf 'DNS=%s\n' "$(awk '/^[[:space:]]*nameserver[[:space:]]/{printf "%s,", $2}' /etc/resolv.conf 2>/dev/null | sed 's/,$//')"
printf 'SWAPTOTAL=%s\n' "$(awk '/^SwapTotal:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'SWAPFREE=%s\n' "$(awk '/^SwapFree:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'TIMEZONE=%s\n' "$(timedatectl show -p Timezone --value 2>/dev/null || cat /etc/timezone 2>/dev/null)"
printf 'NTP=%s\n' "$(timedatectl show -p NTPSynchronized --value 2>/dev/null)"
printf 'NOWUTC=%s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ' 2>/dev/null)"
printf 'LISTEN_BEGIN\n'
ss -ltnH 2>/dev/null | awk '{print $4}' | head -n 32
printf 'LISTEN_END\n'
printf 'ROUTE_BEGIN\n'
ip route show 2>/dev/null | head -n 16
printf 'ROUTE_END\n'
printf 'PROC_BEGIN\n'
ps -eo pid=,pcpu=,pmem=,comm= --sort=-pcpu 2>/dev/null | head -n 8
printf 'PROC_END\n'
printf 'UNITS_BEGIN\n'
systemctl --failed --no-legend --plain 2>/dev/null | head -n 12
printf 'UNITS_END\n'
printf 'DOCKER_BEGIN\n'
docker ps --format '{{.Names}}|{{.Image}}|{{.Status}}' 2>/dev/null | head -n 12
printf 'DOCKER_END\n'
printf 'LOG_BEGIN\n'
if command -v journalctl >/dev/null 2>&1; then
  journalctl -n 80 --no-pager -o short-iso 2>/dev/null
elif [ -r /var/log/syslog ]; then
  tail -n 80 /var/log/syslog 2>/dev/null
elif [ -r /var/log/messages ]; then
  tail -n 80 /var/log/messages 2>/dev/null
elif [ -r /var/log/auth.log ]; then
  tail -n 80 /var/log/auth.log 2>/dev/null
fi
printf '\nLOG_END\n'
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListeningPort {
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub cpu: String,
    pub memory: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInfo {
    pub destination: String,
    pub gateway: Option<String>,
    pub interface: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemInventory {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_cores: Option<u32>,
    pub uptime_seconds: Option<u64>,
    pub load_average: Option<(f32, f32, f32)>,
    pub memory_total: Option<u64>,
    pub memory_available: Option<u64>,
    pub disk_total: Option<u64>,
    pub disk_used: Option<u64>,
    pub ip_addresses: Vec<String>,
    pub dns_servers: Vec<String>,
    pub routes: Vec<RouteInfo>,
    pub swap_total: Option<u64>,
    pub swap_free: Option<u64>,
    pub timezone: Option<String>,
    pub ntp_synchronized: Option<bool>,
    pub current_time_utc: Option<String>,
    pub listening_ports: Vec<ListeningPort>,
    pub processes: Vec<ProcessInfo>,
    pub failed_units: Vec<String>,
    pub containers: Vec<ContainerInfo>,
    pub recent_logs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemOperation {
    StartService { unit: String },
    StopService { unit: String },
    RestartService { unit: String },
    StartContainer { name: String },
    StopContainer { name: String },
    RestartContainer { name: String },
}

impl SystemOperation {
    pub fn label(&self) -> String {
        match self {
            Self::StartService { unit } => format!("启动服务 {unit}"),
            Self::StopService { unit } => format!("停止服务 {unit}"),
            Self::RestartService { unit } => format!("重启服务 {unit}"),
            Self::StartContainer { name } => format!("启动容器 {name}"),
            Self::StopContainer { name } => format!("停止容器 {name}"),
            Self::RestartContainer { name } => format!("重启容器 {name}"),
        }
    }

    fn command(&self) -> Result<String, RuntimeError> {
        let command = match self {
            Self::StartService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl start {unit}")
            }
            Self::StopService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl stop {unit}")
            }
            Self::RestartService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl restart {unit}")
            }
            Self::StartContainer { name } => {
                validate_container_name(name)?;
                format!("docker start {name}")
            }
            Self::StopContainer { name } => {
                validate_container_name(name)?;
                format!("docker stop {name}")
            }
            Self::RestartContainer { name } => {
                validate_container_name(name)?;
                format!("docker restart {name}")
            }
        };
        Ok(command)
    }
}

fn validate_systemd_unit(unit: &str) -> Result<(), RuntimeError> {
    let valid = unit.len() <= 128
        && !unit.starts_with('-')
        && unit.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'@' | b':' | b'-')
        })
        && [".service", ".socket", ".mount", ".timer", ".path", ".scope"]
            .iter()
            .any(|suffix| unit.ends_with(suffix) && unit.len() > suffix.len());
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "systemd 单元名称无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_container_name(name: &str) -> Result<(), RuntimeError> {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return Err(RuntimeError::InvalidArgument(
            "Docker 容器名称无效".to_owned(),
        ));
    };
    let valid = name.len() <= 128
        && first.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "Docker 容器名称无效".to_owned(),
        ));
    }
    Ok(())
}

impl SystemInventory {
    pub fn memory_used(&self) -> Option<u64> {
        let total = self.memory_total?;
        let available = self.memory_available?;
        Some(total.saturating_sub(available))
    }

    pub fn swap_used(&self) -> Option<u64> {
        let total = self.swap_total?;
        let free = self.swap_free?;
        Some(total.saturating_sub(free))
    }
}

pub(crate) async fn run_operation(
    machine: &Machine,
    known_hosts_file: &Path,
    operation: &SystemOperation,
) -> Result<String, RuntimeError> {
    let command = operation.command()?;
    let config = build_ssh_config(machine, known_hosts_file)?;
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let output = match tokio::time::timeout(
        Duration::from_secs(30),
        connection.run_command(&command, cancel.clone(), 64 * 1024),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => {
            let _ = connection.close().await;
            return Err(RuntimeError::InvalidArgument("系统操作请求超时".to_owned()));
        }
    };
    let _ = connection.close().await;
    let stdout = redact_command_output(&output.stdout);
    let stderr = redact_command_output(&output.stderr);
    if output.exit_status != Some(0) {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 失败 (exit {:?}): {}",
            operation.label(),
            output.exit_status,
            detail.chars().take(2_000).collect::<String>()
        )));
    }
    let detail = if stdout.is_empty() { stderr } else { stdout };
    Ok(format!(
        "{} 已完成{}",
        operation.label(),
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {}", detail.chars().take(2_000).collect::<String>())
        }
    ))
}

pub(crate) async fn collect_inventory(
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<SystemInventory, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(&config, cancel.clone()).await?;
    let output = match tokio::time::timeout(
        Duration::from_secs(15),
        connection.run_command(INVENTORY_SCRIPT, cancel.clone(), 64 * 1024),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            let _ = connection.close().await;
            return Err(error.into());
        }
        Err(_) => {
            let _ = connection.close().await;
            return Err(RuntimeError::InvalidArgument("系统盘点请求超时".to_owned()));
        }
    };
    let _ = connection.close().await;
    if output.exit_status.is_some_and(|status| status != 0) && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(RuntimeError::InvalidArgument(format!(
            "系统盘点命令失败 (exit {:?}): {}",
            output.exit_status,
            stderr.trim()
        )));
    }
    Ok(parse_inventory(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_inventory(stdout: &str) -> SystemInventory {
    let mut inventory = SystemInventory::default();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "HOST" => inventory.hostname = value.to_owned(),
            "OS" => inventory.os = value.to_owned(),
            "KERNEL" => inventory.kernel = value.to_owned(),
            "ARCH" => inventory.arch = value.to_owned(),
            "CORES" => inventory.cpu_cores = value.parse().ok(),
            "UPTIME" => inventory.uptime_seconds = value.parse().ok(),
            "LOAD" => {
                let parts = value
                    .split_whitespace()
                    .filter_map(|part| part.parse::<f32>().ok())
                    .collect::<Vec<_>>();
                if parts.len() == 3 {
                    inventory.load_average = Some((parts[0], parts[1], parts[2]));
                }
            }
            "MEMTOTAL" => inventory.memory_total = value.parse().ok(),
            "MEMAVAILABLE" => inventory.memory_available = value.parse().ok(),
            "DISKTOTAL" => inventory.disk_total = value.parse().ok(),
            "DISKUSED" => inventory.disk_used = value.parse().ok(),
            "IPS" => inventory.ip_addresses = parse_ip_list(value),
            "DNS" => inventory.dns_servers = parse_ip_list(value),
            "SWAPTOTAL" => inventory.swap_total = value.parse().ok(),
            "SWAPFREE" => inventory.swap_free = value.parse().ok(),
            "TIMEZONE" if !value.is_empty() => inventory.timezone = Some(value.to_owned()),
            "NTP" => inventory.ntp_synchronized = parse_bool(value),
            "NOWUTC" if !value.is_empty() => inventory.current_time_utc = Some(value.to_owned()),
            _ => {}
        }
    }
    inventory.listening_ports =
        parse_listening_ports(section(stdout, "LISTEN_BEGIN", "LISTEN_END"));
    inventory.routes = parse_routes(section(stdout, "ROUTE_BEGIN", "ROUTE_END"));
    inventory.processes = parse_processes(section(stdout, "PROC_BEGIN", "PROC_END"));
    inventory.failed_units = section(stdout, "UNITS_BEGIN", "UNITS_END")
        .into_iter()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    inventory.containers = parse_containers(section(stdout, "DOCKER_BEGIN", "DOCKER_END"));
    inventory.recent_logs = section(stdout, "LOG_BEGIN", "LOG_END")
        .into_iter()
        .rev()
        .take(120)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(redact_sensitive_log_line)
        .collect();
    inventory
}

fn section<'a>(stdout: &'a str, begin: &str, end: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == begin {
            inside = true;
            continue;
        }
        if trimmed == end {
            inside = false;
            continue;
        }
        if inside && !trimmed.is_empty() {
            lines.push(line);
        }
    }
    lines
}

fn parse_ip_list(value: &str) -> Vec<String> {
    let mut addresses = Vec::new();
    for part in value.split(|ch: char| ch == ',' || ch.is_whitespace()) {
        let part = part.trim();
        if !part.is_empty() && !addresses.iter().any(|existing| existing == part) {
            addresses.push(part.to_owned());
        }
    }
    addresses
}

fn parse_listening_ports(lines: Vec<&str>) -> Vec<ListeningPort> {
    let mut ports = Vec::new();
    for line in lines {
        let Some((address, port)) = line.trim().rsplit_once(':') else {
            continue;
        };
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        let address = if address.is_empty() { "*" } else { address };
        if !ports
            .iter()
            .any(|existing: &ListeningPort| existing.address == address && existing.port == port)
        {
            ports.push(ListeningPort {
                address: address.to_owned(),
                port,
            });
        }
    }
    ports
}

fn parse_processes(lines: Vec<&str>) -> Vec<ProcessInfo> {
    let mut processes = Vec::new();
    for line in lines {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(cpu), Some(memory)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let command = parts.collect::<Vec<_>>().join(" ");
        if command.is_empty() {
            continue;
        }
        processes.push(ProcessInfo {
            pid,
            cpu: cpu.to_owned(),
            memory: memory.to_owned(),
            command,
        });
    }
    processes
}

fn parse_containers(lines: Vec<&str>) -> Vec<ContainerInfo> {
    let mut containers = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() != 3 {
            continue;
        }
        let name = parts[0].trim();
        if name.is_empty() {
            continue;
        }
        containers.push(ContainerInfo {
            name: name.to_owned(),
            image: parts[1].trim().to_owned(),
            status: parts[2].trim().to_owned(),
        });
    }
    containers
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn parse_routes(lines: Vec<&str>) -> Vec<RouteInfo> {
    let mut routes = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(destination) = parts.first() else {
            continue;
        };
        let value_after = |key: &str| {
            parts
                .windows(2)
                .find(|pair| pair[0] == key)
                .map(|pair| pair[1].to_owned())
        };
        routes.push(RouteInfo {
            destination: (*destination).to_owned(),
            gateway: value_after("via"),
            interface: value_after("dev"),
        });
    }
    routes
}

fn redact_command_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(redact_sensitive_log_line)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn redact_sensitive_log_line(line: &str) -> String {
    let trimmed = line.trim_end();
    if trimmed.to_ascii_lowercase().contains("private key") {
        return "[REDACTED PRIVATE KEY]".to_owned();
    }
    let line = redact_url_credentials(trimmed);
    const SENSITIVE_KEYS: [&str; 10] = [
        "password",
        "passwd",
        "pwd",
        "token",
        "secret",
        "api_key",
        "apikey",
        "access_key",
        "authorization",
        "cookie",
    ];
    let tokens = line.split_whitespace().collect::<Vec<_>>();
    let mut output: Vec<String> = Vec::new();
    let mut redact_next = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        if redact_next {
            let lower = token.to_ascii_lowercase();
            redact_next = lower.trim_matches(|character: char| !character.is_ascii_alphanumeric())
                == "bearer"
                || lower.trim_matches(|character: char| !character.is_ascii_alphanumeric())
                    == "basic";
            output.push("[REDACTED]".to_owned());
            index += 1;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        let sensitive = SENSITIVE_KEYS.iter().find_map(|key| {
            let position = lower.find(key)?;
            let after = position + key.len();
            let boundary = token[after..].chars().next();
            if boundary.is_some_and(|character| character.is_ascii_alphanumeric()) {
                return None;
            }
            Some((position, after))
        });
        let Some((position, after)) = sensitive else {
            output.push(token.to_owned());
            index += 1;
            continue;
        };
        // `password=value` / `authorization: value` inside one token.
        if let Some(separator) = token[after..].find(['=', ':']) {
            let separator = after + separator;
            let value = token[separator + 1..]
                .trim_matches(|character: char| {
                    matches!(character, '"' | '\'' | ',' | ';' | '{' | '}' | '[' | ']')
                })
                .to_owned();
            let prefix = &token[..=separator];
            let redact_following = value.is_empty()
                || value.eq_ignore_ascii_case("bearer")
                || value.eq_ignore_ascii_case("basic");
            if redact_following {
                output.push(format!("{prefix} [REDACTED]"));
                redact_next = true;
            } else {
                output.push(format!("{prefix}[REDACTED]"));
            }
            index += 1;
            continue;
        }
        // `password = secret` / `password : secret`: the separator is its own token.
        let bare_key = lower
            .trim_matches(|character: char| !character.is_ascii_alphanumeric() && character != '_');
        if SENSITIVE_KEYS.contains(&bare_key) && index + 1 < tokens.len() {
            let next = tokens[index + 1];
            if let Some(separator) = next.chars().next().filter(|c| *c == '=' || *c == ':') {
                let attached = next[separator.len_utf8()..].trim_matches(|character: char| {
                    matches!(character, '"' | '\'' | ',' | ';' | '{' | '}' | '[' | ']')
                });
                output.push(token.to_owned());
                output.push(separator.to_string());
                if attached.is_empty() {
                    if let Some(value) = tokens.get(index + 2) {
                        let bare = value
                            .trim_matches(|character: char| !character.is_ascii_alphanumeric())
                            .to_ascii_lowercase();
                        redact_next = bare == "bearer" || bare == "basic";
                        output.push("[REDACTED]".to_owned());
                        index += 3;
                        continue;
                    }
                    output.push("[REDACTED]".to_owned());
                    index += 2;
                    continue;
                }
                let bare = attached.to_ascii_lowercase();
                redact_next = bare == "bearer" || bare == "basic";
                output.push("[REDACTED]".to_owned());
                index += 2;
                continue;
            }
        }
        // Keep the key (and punctuation) but hide everything from it onward in
        // this token when it is a bare assignment such as `password:`.
        let masked = format!("{}{}", &token[..position], "[REDACTED]");
        output.push(masked);
        index += 1;
    }
    output.join(" ")
}

fn redact_url_credentials(line: &str) -> String {
    let mut output = line.to_owned();
    let mut search_from = 0_usize;
    while let Some(relative) = output[search_from..].find("://") {
        let start = search_from + relative + 3;
        let authority_end = output[start..]
            .find(|character: char| {
                character.is_whitespace()
                    || matches!(character, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
            })
            .map_or(output.len(), |offset| start + offset);
        let relative_at = output[start..authority_end].rfind('@');
        if let Some(relative_at) = relative_at {
            let at = start + relative_at;
            if let Some(relative_colon) = output[start..at].find(':') {
                let colon = start + relative_colon;
                output.replace_range(colon + 1..at, "[REDACTED]");
                search_from = colon + 1 + "[REDACTED]".len() + 1;
                continue;
            }
            search_from = at + 1;
        } else {
            search_from = authority_end.max(start);
        }
        if search_from >= output.len() {
            break;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use orbit_domain::{MachineInput, SecretString};
    use rand::rngs::ThreadRng;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::task::JoinSet;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    const INVENTORY_OUTPUT: &str = "HOST=edge-node\nOS=Debian GNU/Linux 12\nKERNEL=Linux 6.1.0\nARCH=x86_64\nCORES=4\nUPTIME=86400\nLOAD=0.42 0.31 0.25\nMEMTOTAL=8589934592\nMEMAVAILABLE=4294967296\nDISKTOTAL=107374182400\nDISKUSED=42949672960\n";

    struct EmbeddedExecServer {
        address: SocketAddr,
        cancel: CancellationToken,
        commands: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Drop for EmbeddedExecServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    const DETAILS_OUTPUT: &str = concat!(
        "HOST=edge-node\nOS=Debian GNU/Linux 12\nKERNEL=Linux 6.1.0\nARCH=x86_64\nCORES=4\nUPTIME=86400\nLOAD=0.42 0.31 0.25\nMEMTOTAL=8589934592\nMEMAVAILABLE=4294967296\nDISKTOTAL=107374182400\nDISKUSED=42949672960\n",
        "IPS=10.0.12.8 172.17.0.1\n",
        "DNS=10.0.12.2,1.1.1.1\nSWAPTOTAL=2147483648\nSWAPFREE=1610612736\n",
        "TIMEZONE=Asia/Shanghai\nNTP=yes\nNOWUTC=2026-12-31T19:00:00Z\n",
        "LISTEN_BEGIN\n0.0.0.0:22\n[::]:443\n127.0.0.1:5432\n\nLISTEN_END\n",
        "ROUTE_BEGIN\ndefault via 10.0.12.1 dev eth0 proto dhcp metric 100\n10.0.12.0/24 dev eth0 proto kernel scope link\nROUTE_END\n",
        "PROC_BEGIN\n 1201 12.5 3.2 nginx\n  842  4.0 1.5 postgres: wal writer\nPROC_END\n",
        "UNITS_BEGIN\nnginx.service loaded failed failed A high performance web server\nUNITS_END\n",
        "DOCKER_BEGIN\ngateway-proxy|nginx:1.27|Up 18 days\nDOCKER_END\n",
        "LOG_BEGIN\n2026-12-31T19:00:00Z edge-node app[42]: password=supersecret token=abc Authorization: Bearer xyz\n2026-12-31T19:00:01Z edge-node web[43]: connect https://deploy:topsecret@example.test/app\n2026-12-31T19:00:02Z edge-node systemd[1]: Started nginx.service.\nLOG_END\n"
    );

    impl EmbeddedExecServer {
        async fn start(mut rng: ThreadRng, output: &'static str) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::from_millis(10));
            config.inactivity_timeout = Some(Duration::from_secs(10));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind exec");
            let address = listener.local_addr().expect("exec addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
            let commands_for_loop = Arc::clone(&commands);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let commands = Arc::clone(&commands_for_loop);
                                tasks.spawn(async move {
                                    let handler = ExecServerHandler { output, commands };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
            Self {
                address,
                cancel,
                commands,
            }
        }
    }

    struct ExecServerHandler {
        output: &'static str,
        commands: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl server::Handler for ExecServerHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            _password: &str,
        ) -> Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Ok(mut commands) = self.commands.lock() {
                commands.push(String::from_utf8_lossy(data).into_owned());
            }
            session.channel_success(channel)?;
            session.data(channel, self.output.as_bytes().to_vec())?;
            let _ = session.exit_status_request(channel, 0);
            session.close(channel)?;
            Ok(())
        }
    }

    #[test]
    fn collects_inventory_from_remote_exec_output() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), INVENTORY_OUTPUT));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let inventory = runtime
            .system_inventory_blocking(&node_id)
            .expect("inventory");
        assert_eq!(inventory.hostname, "edge-node");
        assert_eq!(inventory.os, "Debian GNU/Linux 12");
        assert_eq!(inventory.kernel, "Linux 6.1.0");
        assert_eq!(inventory.arch, "x86_64");
        assert_eq!(inventory.cpu_cores, Some(4));
        assert_eq!(inventory.uptime_seconds, Some(86_400));
        assert_eq!(inventory.load_average, Some((0.42, 0.31, 0.25)));
        assert_eq!(inventory.memory_total, Some(8_589_934_592));
        assert_eq!(inventory.memory_used(), Some(4_294_967_296));
        assert_eq!(inventory.disk_total, Some(107_374_182_400));
        assert_eq!(inventory.disk_used, Some(42_949_672_960));
        assert!(inventory.ip_addresses.is_empty());
        assert!(inventory.dns_servers.is_empty());
        assert!(inventory.routes.is_empty());
        assert_eq!(inventory.swap_total, None);
        assert_eq!(inventory.swap_used(), None);
        assert_eq!(inventory.timezone, None);
        assert_eq!(inventory.ntp_synchronized, None);
        assert_eq!(inventory.current_time_utc, None);
        assert!(inventory.listening_ports.is_empty());
        assert!(inventory.processes.is_empty());
        assert!(inventory.failed_units.is_empty());
        assert!(inventory.containers.is_empty());
        assert!(inventory.recent_logs.is_empty());
    }

    #[test]
    fn collects_network_ports_processes_units_and_containers() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), DETAILS_OUTPUT));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Details Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let inventory = runtime
            .system_inventory_blocking(&node_id)
            .expect("inventory");
        assert_eq!(inventory.ip_addresses, vec!["10.0.12.8", "172.17.0.1"]);
        assert_eq!(inventory.dns_servers, vec!["10.0.12.2", "1.1.1.1"]);
        assert_eq!(
            inventory.routes,
            vec![
                RouteInfo {
                    destination: "default".to_owned(),
                    gateway: Some("10.0.12.1".to_owned()),
                    interface: Some("eth0".to_owned()),
                },
                RouteInfo {
                    destination: "10.0.12.0/24".to_owned(),
                    gateway: None,
                    interface: Some("eth0".to_owned()),
                },
            ]
        );
        assert_eq!(inventory.swap_total, Some(2_147_483_648));
        assert_eq!(inventory.swap_used(), Some(536_870_912));
        assert_eq!(inventory.timezone.as_deref(), Some("Asia/Shanghai"));
        assert_eq!(inventory.ntp_synchronized, Some(true));
        assert_eq!(
            inventory.current_time_utc.as_deref(),
            Some("2026-12-31T19:00:00Z")
        );
        assert_eq!(
            inventory.listening_ports,
            vec![
                ListeningPort {
                    address: "0.0.0.0".to_owned(),
                    port: 22,
                },
                ListeningPort {
                    address: "[::]".to_owned(),
                    port: 443,
                },
                ListeningPort {
                    address: "127.0.0.1".to_owned(),
                    port: 5432,
                },
            ]
        );
        assert_eq!(
            inventory.processes,
            vec![
                ProcessInfo {
                    pid: 1201,
                    cpu: "12.5".to_owned(),
                    memory: "3.2".to_owned(),
                    command: "nginx".to_owned(),
                },
                ProcessInfo {
                    pid: 842,
                    cpu: "4.0".to_owned(),
                    memory: "1.5".to_owned(),
                    command: "postgres: wal writer".to_owned(),
                },
            ]
        );
        assert_eq!(
            inventory.failed_units,
            vec!["nginx.service loaded failed failed A high performance web server"]
        );
        assert_eq!(
            inventory.containers,
            vec![ContainerInfo {
                name: "gateway-proxy".to_owned(),
                image: "nginx:1.27".to_owned(),
                status: "Up 18 days".to_owned(),
            }]
        );
        assert_eq!(inventory.recent_logs.len(), 3);
        assert!(!inventory.recent_logs[0].contains("supersecret"));
        assert!(!inventory.recent_logs[0].contains("abc"));
        assert!(!inventory.recent_logs[0].contains("xyz"));
        assert!(inventory.recent_logs[0].contains("password=[REDACTED]"));
        assert!(inventory.recent_logs[0].contains("token=[REDACTED]"));
        assert!(!inventory.recent_logs[1].contains("topsecret"));
        assert!(inventory.recent_logs[1].contains("deploy:[REDACTED]@example.test"));
        assert!(inventory.recent_logs[2].contains("Started nginx.service"));
    }

    #[test]
    fn system_operations_validate_targets_and_run_exact_commands() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server = server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), ""));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Operations".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let result = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::RestartService {
                    unit: "nginx.service".to_owned(),
                },
            )
            .expect("restart service");
        assert!(result.contains("重启服务 nginx.service"));
        runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::StartContainer {
                    name: "gateway-proxy".to_owned(),
                },
            )
            .expect("start container");
        let commands = server.commands.lock().expect("commands").clone();
        assert_eq!(
            commands,
            vec![
                "systemctl restart nginx.service",
                "docker start gateway-proxy"
            ]
        );

        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::RestartService {
                    unit: "nginx.service;rm".to_owned(),
                },
            )
            .expect_err("invalid unit");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::StopContainer {
                    name: "../escape".to_owned(),
                },
            )
            .expect_err("invalid container");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert_eq!(server.commands.lock().expect("commands").len(), 2);
    }

    #[test]
    fn parses_detail_sections_and_skips_malformed_lines() {
        let inventory = parse_inventory(
            "IPS=10.0.0.2 10.0.0.3,10.0.0.2\n\
             DNS=1.1.1.1,8.8.8.8,1.1.1.1\nSWAPTOTAL=bad\nNTP=maybe\n\
             LISTEN_BEGIN\n0.0.0.0:22\nnot-a-port\n[::1]:8080\n0.0.0.0:22\nLISTEN_END\n\
             ROUTE_BEGIN\ndefault via 192.168.1.1 dev eth0\nROUTE_END\n\
             PROC_BEGIN\n12 1.0 2.0 sshd\nbad line\nPROC_END\n\
             DOCKER_BEGIN\nweb|nginx:latest|Up 1 hour\nbroken\nDOCKER_END\n",
        );
        assert_eq!(inventory.ip_addresses, vec!["10.0.0.2", "10.0.0.3"]);
        assert_eq!(inventory.dns_servers, vec!["1.1.1.1", "8.8.8.8"]);
        assert_eq!(
            inventory.routes,
            vec![RouteInfo {
                destination: "default".to_owned(),
                gateway: Some("192.168.1.1".to_owned()),
                interface: Some("eth0".to_owned()),
            }]
        );
        assert_eq!(inventory.swap_total, None);
        assert_eq!(inventory.ntp_synchronized, None);
        assert_eq!(
            inventory.listening_ports,
            vec![
                ListeningPort {
                    address: "0.0.0.0".to_owned(),
                    port: 22,
                },
                ListeningPort {
                    address: "[::1]".to_owned(),
                    port: 8080,
                },
            ]
        );
        assert_eq!(
            inventory.processes,
            vec![ProcessInfo {
                pid: 12,
                cpu: "1.0".to_owned(),
                memory: "2.0".to_owned(),
                command: "sshd".to_owned(),
            }]
        );
        assert_eq!(
            inventory.containers,
            vec![ContainerInfo {
                name: "web".to_owned(),
                image: "nginx:latest".to_owned(),
                status: "Up 1 hour".to_owned(),
            }]
        );
    }

    #[test]
    fn parses_partial_inventory_without_panicking() {
        let inventory = parse_inventory("HOST=only-host\nLOAD=bad\nMEMTOTAL=abc\n");
        assert_eq!(inventory.hostname, "only-host");
        assert_eq!(inventory.os, "");
        assert_eq!(inventory.load_average, None);
        assert_eq!(inventory.memory_total, None);

        let without_available = parse_inventory("MEMTOTAL=8589934592\n");
        assert_eq!(without_available.memory_total, Some(8_589_934_592));
        assert_eq!(without_available.memory_used(), None);
    }

    #[test]
    fn redacts_spaced_assignments_and_keeps_url_boundaries() {
        let redacted = redact_sensitive_log_line("password = super-secret");
        assert!(!redacted.contains("super-secret"));
        assert!(redacted.contains("password = [REDACTED]"));

        let redacted = redact_sensitive_log_line("Authorization: Bearer abc.def.ghi");
        assert!(!redacted.contains("abc.def.ghi"));
        assert!(redacted.contains("Authorization: [REDACTED]"));

        let redacted = redact_sensitive_log_line("token: refresh_token_value");
        assert!(!redacted.contains("refresh_token_value"));

        let redacted =
            redact_sensitive_log_line("fetch https://user:pass@example.com/a and mention @someone");
        assert!(!redacted.contains("pass"));
        assert!(redacted.contains("and mention @someone"));
    }

    #[test]
    fn rejects_invalid_systemd_unit_names() {
        assert!(validate_systemd_unit("nginx.service").is_ok());
        assert!(validate_systemd_unit("-x.service").is_err());
        assert!(validate_systemd_unit(".service").is_err());
        assert!(validate_systemd_unit("nginx").is_err());
        assert!(validate_systemd_unit("nginx.service; rm").is_err());
    }
}
