use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use russh::keys::PublicKey;

use crate::error::TransportError;
use crate::ssh::host_key_fingerprint;

pub const MAX_KNOWN_HOSTS_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHostKey {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub public_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedKey {
    algorithm: String,
    fingerprint: String,
    public_key: String,
}

pub fn parse_known_hosts(
    text: &str,
    target_host: Option<&str>,
    target_port: u16,
) -> Vec<KnownHostKey> {
    let target = target_host
        .map(normalize_target_host)
        .filter(|host| !host.is_empty());
    let mut results = Vec::new();
    for raw_line in text.replace('\r', "").lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            continue;
        }
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 3 {
            continue;
        }
        let Some(parsed) = parse_public_key(fields[1], fields[2]) else {
            continue;
        };
        for (host, port) in parse_host_field(fields[0]) {
            if target.as_ref().is_some_and(|expected| expected != &host)
                || target_host.is_some() && port != target_port
            {
                continue;
            }
            results.push(KnownHostKey {
                host: host.clone(),
                port,
                algorithm: parsed.algorithm.clone(),
                fingerprint: parsed.fingerprint.clone(),
                public_key: parsed.public_key.clone(),
            });
        }
    }
    results.sort_by(|left, right| {
        key_priority(&left.algorithm)
            .cmp(&key_priority(&right.algorithm))
            .then_with(|| left.algorithm.cmp(&right.algorithm))
            .then_with(|| left.fingerprint.cmp(&right.fingerprint))
    });
    results
}

pub fn read_known_hosts(path: &Path) -> Result<Option<String>, TransportError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(TransportError::UnsafeKnownHosts(format!(
                "{}: {error}",
                path.display()
            )));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(TransportError::UnsafeKnownHosts(format!(
            "{} 不是普通文件",
            path.display()
        )));
    }
    if metadata.len() > MAX_KNOWN_HOSTS_BYTES as u64 {
        return Err(TransportError::KnownHostsTooLarge);
    }
    let bytes = fs::read(path).map_err(|error| {
        TransportError::UnsafeKnownHosts(format!("{}: {error}", path.display()))
    })?;
    if bytes.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(TransportError::KnownHostsTooLarge);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| TransportError::UnsafeKnownHosts("known_hosts 不是有效 UTF-8".to_owned()))
}

pub fn matching_host_keys(
    path: &Path,
    host: &str,
    port: u16,
) -> Result<Vec<KnownHostKey>, TransportError> {
    let Some(text) = read_known_hosts(path)? else {
        return Ok(Vec::new());
    };
    Ok(parse_known_hosts(&text, Some(host), port))
}

pub fn preferred_host_key(
    path: &Path,
    host: &str,
    port: u16,
) -> Result<Option<KnownHostKey>, TransportError> {
    Ok(matching_host_keys(path, host, port)?.into_iter().next())
}

pub fn known_host_pin(
    path: &Path,
    host: &str,
    port: u16,
) -> Result<Option<String>, TransportError> {
    Ok(preferred_host_key(path, host, port)?.map(|key| key.fingerprint))
}

pub fn upsert_known_host_key(
    path: &Path,
    host: &str,
    port: u16,
    public_key: &PublicKey,
) -> Result<KnownHostKey, TransportError> {
    if port == 0 {
        return Err(TransportError::InvalidEndpoint);
    }
    let normalized_host = normalize_target_host(host);
    if normalized_host.is_empty() {
        return Err(TransportError::InvalidEndpoint);
    }
    let encoded = public_key
        .to_openssh()
        .map_err(|error| TransportError::Ssh(error.to_string()))?;
    let key_fields = encoded.split_whitespace().collect::<Vec<_>>();
    if key_fields.len() < 2 {
        return Err(TransportError::Ssh("无法编码 OpenSSH 主机公钥".to_owned()));
    }
    let public_key = format!("{} {}", key_fields[0], key_fields[1]);
    let parsed_key = public_key_from_record(key_fields[0], key_fields[1])?;
    let record = KnownHostKey {
        host: normalized_host.clone(),
        port,
        algorithm: key_fields[0].to_owned(),
        fingerprint: host_key_fingerprint(&parsed_key),
        public_key,
    };

    let existing = read_known_hosts(path)?.unwrap_or_default();
    let mut retained = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
            retained.push(line.to_owned());
            continue;
        }
        let fields = trimmed.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 3
            || !parse_host_field(fields[0])
                .into_iter()
                .any(|(entry_host, entry_port)| entry_host == normalized_host && entry_port == port)
        {
            retained.push(line.to_owned());
        }
    }
    let host_field = known_hosts_target(&normalized_host, port);
    retained.push(format!("{host_field} {}", record.public_key));
    let mut content = retained.join("\n");
    content.push('\n');
    if content.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(TransportError::KnownHostsTooLarge);
    }
    atomic_write_private(path, content.as_bytes())?;
    Ok(record)
}

pub fn upsert_known_host_line(
    path: &Path,
    host: &str,
    port: u16,
    public_key_line: &str,
) -> Result<KnownHostKey, TransportError> {
    let public_key = PublicKey::from_openssh(public_key_line.trim())
        .map_err(|error| TransportError::Ssh(error.to_string()))?;
    upsert_known_host_key(path, host, port, &public_key)
}

/// Validates a probe's OpenSSH public key line against its claimed
/// fingerprint without touching `known_hosts`, returning the verified
/// fingerprint and algorithm.
pub fn verify_public_key_fingerprint(
    public_key_line: &str,
    expected_fingerprint: &str,
) -> Result<(String, String), TransportError> {
    let public_key = PublicKey::from_openssh(public_key_line.trim())
        .map_err(|error| TransportError::Ssh(error.to_string()))?;
    let fingerprint = host_key_fingerprint(&public_key);
    if fingerprint != expected_fingerprint {
        return Err(TransportError::Ssh("主机公钥与声明的指纹不一致".to_owned()));
    }
    let encoded = public_key
        .to_openssh()
        .map_err(|error| TransportError::Ssh(error.to_string()))?;
    let algorithm = encoded
        .split_whitespace()
        .next()
        .unwrap_or("unknown")
        .to_owned();
    Ok((fingerprint, algorithm))
}

pub fn remove_known_host_keys(path: &Path, host: &str, port: u16) -> Result<bool, TransportError> {
    if port == 0 {
        return Err(TransportError::InvalidEndpoint);
    }
    let normalized_host = normalize_target_host(host);
    if normalized_host.is_empty() {
        return Err(TransportError::InvalidEndpoint);
    }
    let Some(existing) = read_known_hosts(path)? else {
        return Ok(false);
    };
    let mut retained = Vec::new();
    let mut removed = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
            retained.push(line.to_owned());
            continue;
        }
        let fields = trimmed.split_whitespace().collect::<Vec<_>>();
        let matches_target = fields.len() >= 3
            && parse_host_field(fields[0])
                .into_iter()
                .any(|(entry_host, entry_port)| {
                    entry_host == normalized_host && entry_port == port
                });
        if matches_target {
            removed = true;
        } else {
            retained.push(line.to_owned());
        }
    }
    if !removed {
        return Ok(false);
    }
    let mut content = retained.join("\n");
    if !content.is_empty() {
        content.push('\n');
    }
    atomic_write_private(path, content.as_bytes())?;
    Ok(true)
}

fn normalize_target_host(host: &str) -> String {
    let trimmed = host.trim();
    let unwrapped = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    unwrapped.to_ascii_lowercase()
}

fn parse_host_field(field: &str) -> Vec<(String, u16)> {
    if field.starts_with('|') || field.starts_with('@') {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() || part.starts_with('|') || part.starts_with('@') {
            continue;
        }
        if let Some(rest) = part.strip_prefix('[') {
            let Some((host, port)) = rest.split_once("]:") else {
                continue;
            };
            let Ok(port) = port.parse::<u16>() else {
                continue;
            };
            let host = normalize_target_host(host);
            if !host.is_empty() && port != 0 {
                entries.push((host, port));
            }
            continue;
        }
        if part.parse::<Ipv6Addr>().is_ok() {
            entries.push((part.to_ascii_lowercase(), 22));
            continue;
        }
        let host = normalize_target_host(part);
        if !host.is_empty() {
            entries.push((host, 22));
        }
    }
    entries
}

fn known_hosts_target(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

fn parse_public_key(key_type: &str, encoded: &str) -> Option<ParsedKey> {
    let key_type = key_type.trim().to_ascii_lowercase();
    let wire_type = match key_type.as_str() {
        "rsa-sha2-256" | "rsa-sha2-512" => "ssh-rsa",
        _ => key_type.as_str(),
    };
    let public_key = PublicKey::from_openssh(&format!("{wire_type} {encoded}")).ok()?;
    let serialized = public_key.to_openssh().ok()?;
    let fields = serialized.split_whitespace().collect::<Vec<_>>();
    if fields.len() < 2 {
        return None;
    }
    Some(ParsedKey {
        algorithm: key_type,
        fingerprint: host_key_fingerprint(&public_key),
        public_key: format!("{} {}", fields[0], fields[1]),
    })
}

fn public_key_from_record<'a>(
    algorithm: &'a str,
    encoded: &'a str,
) -> Result<PublicKey, TransportError> {
    let wire_type = match algorithm {
        "rsa-sha2-256" | "rsa-sha2-512" => "ssh-rsa",
        _ => algorithm,
    };
    PublicKey::from_openssh(&format!("{wire_type} {encoded}"))
        .map_err(|error| TransportError::Ssh(error.to_string()))
}

fn key_priority(algorithm: &str) -> usize {
    match algorithm {
        "ssh-ed25519" => 0,
        "sk-ssh-ed25519@openssh.com" => 1,
        value if value.starts_with("ecdsa-sha2-") => 2,
        "rsa-sha2-512" => 3,
        "rsa-sha2-256" => 4,
        "ssh-rsa" => 5,
        "sk-ecdsa-sha2-nistp256@openssh.com" => 6,
        _ => 10,
    }
}

fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), TransportError> {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(TransportError::UnsafeKnownHosts(format!(
            "{} 不是普通文件",
            path.display()
        )));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| {
        TransportError::UnsafeKnownHosts(format!("{}: {error}", parent.display()))
    })?;
    let temporary = temporary_path(path)?;
    let result = (|| -> Result<(), TransportError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            TransportError::UnsafeKnownHosts(format!("{}: {error}", temporary.display()))
        })?;
        file.write_all(bytes).map_err(|error| {
            TransportError::UnsafeKnownHosts(format!("{}: {error}", temporary.display()))
        })?;
        file.sync_all().map_err(|error| {
            TransportError::UnsafeKnownHosts(format!("{}: {error}", temporary.display()))
        })?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| {
            TransportError::UnsafeKnownHosts(format!("{}: {error}", path.display()))
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn temporary_path(path: &Path) -> Result<PathBuf, TransportError> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| TransportError::UnsafeKnownHosts("known_hosts 路径无效".to_owned()))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    Ok(parent.join(format!(".{name}.{}.{stamp}.tmp", std::process::id())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{Algorithm, PrivateKey};

    fn key() -> PublicKey {
        let mut rng = rand::rng();
        let private = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("private key");
        private.public_key().clone()
    }

    #[test]
    fn parses_targets_ports_aliases_and_skips_hashed_or_malformed_entries() {
        let first = key();
        let second = key();
        let first_encoded = first.to_openssh().unwrap();
        let second_encoded = second.to_openssh().unwrap();
        let first_parts = first_encoded.split_whitespace().collect::<Vec<_>>();
        let second_parts = second_encoded.split_whitespace().collect::<Vec<_>>();
        let text = format!(
            "# comment\n\
             |1|hashed|entry ssh-ed25519 {}\n\
             [example.internal]:2222,other.internal ssh-ed25519 {}\n\
             2001:db8::1 ssh-ed25519 {}\n\
             bad line\n",
            first_parts[1], second_parts[1], first_parts[1]
        );
        let entries = parse_known_hosts(&text, Some("EXAMPLE.internal"), 2222);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].fingerprint, host_key_fingerprint(&second));
        assert_eq!(entries[0].port, 2222);
        let ipv6 = parse_known_hosts(&text, Some("2001:db8::1"), 22);
        assert_eq!(ipv6.len(), 1);
        assert_eq!(ipv6[0].fingerprint, host_key_fingerprint(&first));
        assert!(parse_known_hosts(&text, Some("hashed"), 22).is_empty());
    }

    #[test]
    fn known_hosts_upsert_replaces_target_preserves_other_lines_and_is_private() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known-hosts");
        let first = key();
        let second = key();
        upsert_known_host_key(&path, "example.internal", 2222, &first).unwrap();
        let record = upsert_known_host_key(&path, "EXAMPLE.internal", 2222, &second).unwrap();
        assert_eq!(record.fingerprint, host_key_fingerprint(&second));
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse_known_hosts(&text, Some("example.internal"), 2222).len(),
            1
        );
        assert!(text.contains("[example.internal]:2222"));
        assert_eq!(
            known_host_pin(&path, "example.internal", 2222).unwrap(),
            Some(record.fingerprint)
        );
        assert!(preferred_host_key(&path, "missing", 22).unwrap().is_none());
        upsert_known_host_key(&path, "other.internal", 22, &first).unwrap();
        assert!(remove_known_host_keys(&path, "EXAMPLE.internal", 2222).unwrap());
        assert!(!remove_known_host_keys(&path, "example.internal", 2222).unwrap());
        assert!(
            known_host_pin(&path, "example.internal", 2222)
                .unwrap()
                .is_none()
        );
        assert!(
            known_host_pin(&path, "other.internal", 22)
                .unwrap()
                .is_some()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn known_hosts_rejects_symlinks_and_oversized_files() {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            let real = directory.path().join("real");
            fs::write(&real, "").unwrap();
            let link = directory.path().join("known-hosts");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(matches!(
                read_known_hosts(&link),
                Err(TransportError::UnsafeKnownHosts(_))
            ));
        }
        let large = directory.path().join("large");
        let file = fs::File::create(&large).unwrap();
        file.set_len((MAX_KNOWN_HOSTS_BYTES + 1) as u64).unwrap();
        assert_eq!(
            read_known_hosts(&large).unwrap_err(),
            TransportError::KnownHostsTooLarge
        );
    }

    #[test]
    fn verifies_public_key_fingerprint_before_writing_known_hosts() {
        let public_key = key();
        let encoded = public_key.to_openssh().expect("encoded");
        let fingerprint = host_key_fingerprint(&public_key);
        let (verified, algorithm) =
            verify_public_key_fingerprint(&encoded, &fingerprint).expect("verified");
        assert_eq!(verified, fingerprint);
        assert_eq!(algorithm, "ssh-ed25519");
        assert!(verify_public_key_fingerprint(&encoded, "SHA256:wrong").is_err());
        assert!(verify_public_key_fingerprint("not-a-key", &fingerprint).is_err());
    }
}
