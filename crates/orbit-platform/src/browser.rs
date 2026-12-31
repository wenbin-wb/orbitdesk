use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use thiserror::Error;
use url::Url;

pub const PROFILE_ROOT_NAME: &str = "external-browser-profiles";
pub const CHROME_PATH_ENV: &str = "ORBITDESK_CHROME_PATH";
const MAX_URL_LENGTH: usize = 8192;
const MAX_SEARCH_LENGTH: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Darwin,
    Windows,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Darwin
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCandidate {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BrowserError {
    #[error("浏览器地址格式无效")]
    InvalidUrl,
    #[error("服务器浏览器只允许访问 HTTP 或 HTTPS 地址")]
    UnsupportedScheme,
    #[error("浏览器地址过长")]
    UrlTooLong,
    #[error("搜索关键词过长")]
    SearchTooLong,
    #[error("本机浏览器的 SOCKS 端口无效")]
    InvalidProxyPort,
    #[error("缺少本机浏览器的节点 Profile 目录")]
    MissingProfileDirectory,
    #[error("缺少应用用户数据目录")]
    MissingUserDataDirectory,
    #[error("缺少节点标识")]
    MissingMachineId,
    #[error("本机浏览器的节点 Profile 路径不是安全目录")]
    ProfileUnsafe,
    #[error("拒绝清理 Profile 根目录之外的路径")]
    ProfileOutsideRoot,
    #[error("本机浏览器操作失败: {0}")]
    Io(String),
}

impl BrowserError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidUrl
            | Self::UnsupportedScheme
            | Self::UrlTooLong
            | Self::SearchTooLong
            | Self::InvalidProxyPort
            | Self::MissingProfileDirectory
            | Self::MissingUserDataDirectory
            | Self::MissingMachineId => "INVALID_ARGUMENT",
            Self::ProfileUnsafe => "CHROME_PROFILE_UNSAFE",
            Self::ProfileOutsideRoot => "INVALID_ARGUMENT",
            Self::Io(_) => "CHROME_PROFILE_IO",
        }
    }
}

impl From<std::io::Error> for BrowserError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

pub fn normalize_browser_url(value: &str) -> Result<String, BrowserError> {
    let raw = value.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("about:blank") {
        return Ok(String::new());
    }

    if has_scheme_separator(raw) {
        if js_length(raw) > MAX_URL_LENGTH {
            return Err(BrowserError::UrlTooLong);
        }
        let parsed = Url::parse(raw).map_err(|_| BrowserError::InvalidUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(BrowserError::UnsupportedScheme);
        }
        return Ok(parsed.to_string());
    }

    if looks_like_unsupported_scheme(raw) && !looks_like_host_port_prefix(raw) {
        return Err(BrowserError::UnsupportedScheme);
    }

    if looks_like_host_input(raw) {
        let parsed = Url::parse(&format!("http://{raw}")).map_err(|_| BrowserError::InvalidUrl)?;
        if parsed.scheme() != "http" || parsed.host_str().is_none() {
            return Err(BrowserError::InvalidUrl);
        }
        return Ok(parsed.to_string());
    }

    if js_length(raw) > MAX_SEARCH_LENGTH {
        return Err(BrowserError::SearchTooLong);
    }
    Ok(format!(
        "https://www.baidu.com/s?wd={}",
        encode_uri_component(raw)
    ))
}

pub fn browser_candidates(
    platform: Platform,
    home_directory: &Path,
    env: &BTreeMap<String, String>,
) -> Vec<BrowserCandidate> {
    let mut candidates = Vec::new();
    if let Some(override_path) = env
        .get(CHROME_PATH_ENV)
        .map(|value| expand_home(value.trim(), home_directory))
        .filter(|value| !value.as_os_str().is_empty())
    {
        candidates.push(BrowserCandidate {
            id: "custom".to_owned(),
            name: "Chrome".to_owned(),
            executable: override_path,
        });
    }

    match platform {
        Platform::Darwin => {
            let roots = [
                PathBuf::from("/Applications"),
                home_directory.join("Applications"),
            ];
            let definitions = [
                (
                    "chrome",
                    "Google Chrome",
                    "Google Chrome.app",
                    "Google Chrome",
                ),
                (
                    "edge",
                    "Microsoft Edge",
                    "Microsoft Edge.app",
                    "Microsoft Edge",
                ),
                ("chromium", "Chromium", "Chromium.app", "Chromium"),
                (
                    "brave",
                    "Brave Browser",
                    "Brave Browser.app",
                    "Brave Browser",
                ),
            ];
            for (id, name, bundle, executable) in definitions {
                for root in &roots {
                    candidates.push(BrowserCandidate {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        executable: root
                            .join(bundle)
                            .join("Contents")
                            .join("MacOS")
                            .join(executable),
                    });
                }
            }
        }
        Platform::Windows => {
            let roots = [
                env.get("PROGRAMFILES").map(PathBuf::from),
                env.get("PROGRAMFILES(X86)").map(PathBuf::from),
                env.get("LOCALAPPDATA").map(PathBuf::from),
            ]
            .into_iter()
            .flatten();
            let definitions: [(&str, &str, &[&str]); 4] = [
                (
                    "chrome",
                    "Google Chrome",
                    &["Google", "Chrome", "Application", "chrome.exe"],
                ),
                (
                    "edge",
                    "Microsoft Edge",
                    &["Microsoft", "Edge", "Application", "msedge.exe"],
                ),
                (
                    "chromium",
                    "Chromium",
                    &["Chromium", "Application", "chrome.exe"],
                ),
                (
                    "brave",
                    "Brave",
                    &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
                ),
            ];
            for root in roots {
                for (id, name, parts) in definitions {
                    let mut executable = root.clone();
                    for part in parts {
                        executable.push(part);
                    }
                    candidates.push(BrowserCandidate {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        executable,
                    });
                }
            }
        }
        Platform::Linux => {
            let definitions: [(&str, &str, &[&str]); 4] = [
                (
                    "chrome",
                    "Google Chrome",
                    &[
                        "/usr/bin/google-chrome",
                        "/usr/bin/google-chrome-stable",
                        "/opt/google/chrome/chrome",
                    ],
                ),
                (
                    "chromium",
                    "Chromium",
                    &[
                        "/usr/bin/chromium",
                        "/usr/bin/chromium-browser",
                        "/snap/bin/chromium",
                    ],
                ),
                (
                    "edge",
                    "Microsoft Edge",
                    &["/usr/bin/microsoft-edge", "/usr/bin/microsoft-edge-stable"],
                ),
                (
                    "brave",
                    "Brave",
                    &["/usr/bin/brave-browser", "/usr/bin/brave"],
                ),
            ];
            for (id, name, executables) in definitions {
                for executable in executables {
                    candidates.push(BrowserCandidate {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        executable: PathBuf::from(executable),
                    });
                }
            }
        }
    }
    candidates
}

pub fn find_installed_browser(candidates: &[BrowserCandidate]) -> Option<BrowserCandidate> {
    candidates.iter().find_map(|candidate| {
        let metadata = fs::metadata(&candidate.executable).ok()?;
        metadata.is_file().then(|| candidate.clone())
    })
}

pub fn profile_directory_for(
    user_data_directory: &Path,
    machine_id: &str,
) -> Result<PathBuf, BrowserError> {
    if user_data_directory.as_os_str().is_empty() {
        return Err(BrowserError::MissingUserDataDirectory);
    }
    let machine_id = machine_id.trim();
    if machine_id.is_empty() {
        return Err(BrowserError::MissingMachineId);
    }
    let digest = Sha256::digest(machine_id.as_bytes());
    let mut hash = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(&mut hash, "{byte:02x}");
    }
    Ok(user_data_directory.join(PROFILE_ROOT_NAME).join(hash))
}

pub fn ensure_profile_directory(
    user_data_directory: &Path,
    machine_id: &str,
) -> Result<PathBuf, BrowserError> {
    let root = profile_root(user_data_directory)?;
    fs::create_dir_all(&root)?;
    restrict_directory_permissions(&root)?;
    ensure_real_directory(&root)?;

    let directory = profile_directory_for(user_data_directory, machine_id)?;
    match fs::symlink_metadata(&directory) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(BrowserError::ProfileUnsafe);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&directory)?;
        }
        Err(error) => return Err(error.into()),
    }
    restrict_directory_permissions(&directory)?;
    Ok(directory)
}

pub fn remove_profile_directory(
    user_data_directory: &Path,
    machine_id: &str,
) -> Result<(), BrowserError> {
    let root = profile_root(user_data_directory)?;
    let directory = profile_directory_for(user_data_directory, machine_id)?;
    if !directory.starts_with(&root) {
        return Err(BrowserError::ProfileOutsideRoot);
    }
    match fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(BrowserError::ProfileUnsafe);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(BrowserError::ProfileUnsafe);
        }
        Ok(_) => fs::remove_dir_all(&directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn build_chrome_arguments(
    proxy_port: u16,
    profile_directory: &Path,
    initial_url: &str,
) -> Result<Vec<String>, BrowserError> {
    if proxy_port == 0 {
        return Err(BrowserError::InvalidProxyPort);
    }
    if profile_directory.as_os_str().is_empty() {
        return Err(BrowserError::MissingProfileDirectory);
    }
    let mut arguments = vec![
        format!("--user-data-dir={}", profile_directory.display()),
        format!("--proxy-server=socks5://127.0.0.1:{proxy_port}"),
        "--proxy-bypass-list=<-loopback>".to_owned(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        "--disable-quic".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-sync".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-background-mode".to_owned(),
    ];
    let initial_url = normalize_browser_url(initial_url)?;
    if !initial_url.is_empty() {
        arguments.push(initial_url);
    }
    Ok(arguments)
}

fn profile_root(user_data_directory: &Path) -> Result<PathBuf, BrowserError> {
    if user_data_directory.as_os_str().is_empty() {
        return Err(BrowserError::MissingUserDataDirectory);
    }
    Ok(user_data_directory.join(PROFILE_ROOT_NAME))
}

fn ensure_real_directory(path: &Path) -> Result<(), BrowserError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(BrowserError::ProfileUnsafe);
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_directory_permissions(path: &Path) -> Result<(), BrowserError> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_directory_permissions(_path: &Path) -> Result<(), BrowserError> {
    Ok(())
}

fn expand_home(value: &str, home_directory: &Path) -> PathBuf {
    if value == "~" {
        return home_directory.to_path_buf();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return home_directory.join(rest);
    }
    PathBuf::from(value)
}

fn has_scheme_separator(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    is_scheme(scheme)
}

fn looks_like_unsupported_scheme(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    let prefix = &value[..colon];
    if !is_scheme(prefix) {
        return false;
    }
    let lower = prefix.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "javascript"
            | "data"
            | "file"
            | "blob"
            | "about"
            | "chrome"
            | "devtools"
            | "ftp"
            | "mailto"
            | "tel"
    )
}

fn looks_like_host_port_prefix(value: &str) -> bool {
    let prefix_end = value.find(['/', '?', '#']).unwrap_or(value.len());
    let prefix = &value[..prefix_end];
    let Some((host, port)) = prefix.rsplit_once(':') else {
        return false;
    };
    !host.is_empty()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        && (1..=5).contains(&port.len())
        && port.bytes().all(|byte| byte.is_ascii_digit())
}

fn looks_like_host_input(value: &str) -> bool {
    let prefix_end = value.find(['/', '?', '#']).unwrap_or(value.len());
    let authority = &value[..prefix_end];
    if authority.is_empty() {
        return false;
    }

    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return false;
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
        {
            return false;
        }
        return tail.is_empty() || valid_port_suffix(tail);
    }

    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => {
            if !valid_port_suffix(&format!(":{port}")) {
                return false;
            }
            (host, Some(port))
        }
        None => (authority, None),
    };
    let _ = port;
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if host.contains('.')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        let labels = host.split('.').collect::<Vec<_>>();
        return labels.len() == 4
            && labels.iter().all(|label| {
                (1..=3).contains(&label.len()) && label.bytes().all(|b| b.is_ascii_digit())
            });
    }
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
}

fn valid_port_suffix(value: &str) -> bool {
    let Some(port) = value.strip_prefix(':') else {
        return false;
    };
    (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_scheme(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
}

fn js_length(value: &str) -> usize {
    value.encode_utf16().count()
}

fn encode_uri_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn browser_urls_match_legacy_normalization_and_security_rules() {
        assert_eq!(normalize_browser_url("").unwrap(), "");
        assert_eq!(normalize_browser_url("about:blank").unwrap(), "");
        assert_eq!(
            normalize_browser_url("http://127.0.0.1:8080/admin").unwrap(),
            "http://127.0.0.1:8080/admin"
        );
        assert_eq!(
            normalize_browser_url("10.0.0.8:9090/status").unwrap(),
            "http://10.0.0.8:9090/status"
        );
        assert_eq!(
            normalize_browser_url("grafana:3000").unwrap(),
            "http://grafana:3000/"
        );
        assert_eq!(
            normalize_browser_url("prometheus").unwrap(),
            "http://prometheus/"
        );
        assert_eq!(
            normalize_browser_url("service_name:8080/api").unwrap(),
            "http://service_name:8080/api"
        );
        assert_eq!(
            normalize_browser_url("[::1]:8080/x").unwrap(),
            "http://[::1]:8080/x"
        );
        assert_eq!(
            normalize_browser_url("--disable-web-security").unwrap(),
            "http://--disable-web-security/"
        );
        assert_eq!(
            normalize_browser_url("http://例子.测试/x").unwrap(),
            "http://xn--fsqu00a.xn--0zwm56d/x"
        );
        assert_eq!(
            normalize_browser_url("foo..bar").unwrap(),
            "https://www.baidu.com/s?wd=foo..bar"
        );
        assert_eq!(
            normalize_browser_url("hello world").unwrap(),
            "https://www.baidu.com/s?wd=hello%20world"
        );
        assert_eq!(
            normalize_browser_url("内部监控").unwrap(),
            "https://www.baidu.com/s?wd=%E5%86%85%E9%83%A8%E7%9B%91%E6%8E%A7"
        );

        for invalid in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hello",
            "ftp://internal.example/file",
        ] {
            assert_eq!(
                normalize_browser_url(invalid).unwrap_err().code(),
                "INVALID_ARGUMENT"
            );
        }
    }

    #[test]
    fn browser_candidates_respect_platform_order_and_override() {
        let home = Path::new("/Users/demo");
        let darwin = browser_candidates(Platform::Darwin, home, &env(&[]));
        assert_eq!(darwin[0].id, "chrome");
        assert_eq!(
            darwin[0].executable,
            Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
        );
        assert_eq!(
            darwin[1].executable,
            Path::new("/Users/demo/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
        );

        let override_candidates = browser_candidates(
            Platform::Linux,
            Path::new("/home/demo"),
            &env(&[(CHROME_PATH_ENV, "~/bin/my-chrome")]),
        );
        assert_eq!(override_candidates[0].id, "custom");
        assert_eq!(
            override_candidates[0].executable,
            Path::new("/home/demo/bin/my-chrome")
        );

        let windows = browser_candidates(
            Platform::Windows,
            Path::new("C:/Users/demo"),
            &env(&[("PROGRAMFILES", "C:/Program Files")]),
        );
        assert_eq!(windows[0].id, "chrome");
        assert!(
            windows[0]
                .executable
                .to_string_lossy()
                .ends_with("chrome.exe")
        );
    }

    #[test]
    fn installed_browser_and_profile_directories_are_isolated_and_safe() {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("chrome");
        fs::write(&executable, b"test").unwrap();
        let installed = find_installed_browser(&[
            BrowserCandidate {
                id: "missing".to_owned(),
                name: "Missing".to_owned(),
                executable: root.path().join("missing"),
            },
            BrowserCandidate {
                id: "chrome".to_owned(),
                name: "Chrome".to_owned(),
                executable: executable.clone(),
            },
        ])
        .unwrap();
        assert_eq!(installed.executable, executable);

        let first = ensure_profile_directory(root.path(), "machine-a").unwrap();
        let second = ensure_profile_directory(root.path(), "machine-b").unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir());
        assert!(second.is_dir());
        assert_eq!(
            profile_directory_for(root.path(), "machine-a").unwrap(),
            first
        );

        remove_profile_directory(root.path(), "machine-a").unwrap();
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[cfg(unix)]
    #[test]
    fn profile_directory_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let profile_root = root.path().join(PROFILE_ROOT_NAME);
        fs::create_dir(&profile_root).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = profile_directory_for(root.path(), "machine-a").unwrap();
        symlink(outside.path(), &target).unwrap();

        assert_eq!(
            ensure_profile_directory(root.path(), "machine-a")
                .unwrap_err()
                .code(),
            "CHROME_PROFILE_UNSAFE"
        );
        assert_eq!(
            remove_profile_directory(root.path(), "machine-a")
                .unwrap_err()
                .code(),
            "CHROME_PROFILE_UNSAFE"
        );
        assert!(outside.path().exists());
    }

    #[test]
    fn launch_arguments_force_all_traffic_through_node_proxy() {
        let profile = Path::new("/tmp/orbit-profile");
        let args = build_chrome_arguments(41001, profile, "grafana:3000/dashboard").unwrap();
        assert!(args.contains(&"--user-data-dir=/tmp/orbit-profile".to_owned()));
        assert!(args.contains(&"--proxy-server=socks5://127.0.0.1:41001".to_owned()));
        assert!(args.contains(&"--proxy-bypass-list=<-loopback>".to_owned()));
        assert!(
            args.contains(&"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned())
        );
        assert!(args.contains(&"--disable-quic".to_owned()));
        assert_eq!(args.last().unwrap(), "http://grafana:3000/dashboard");
        assert_eq!(
            build_chrome_arguments(0, profile, "").unwrap_err().code(),
            "INVALID_ARGUMENT"
        );
    }
}
