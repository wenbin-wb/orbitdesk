use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orbit_sync::{
    CnbClient, CnbConfig, GitLabClient, GitLabConfig, GiteaClient, GiteaConfig, GiteeClient,
    GiteeConfig, MAX_SYNC_FILE_BYTES, PushCondition, RemoteSyncError, SyncProvider,
};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct MockResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    declared_content_length: Option<usize>,
}

impl MockResponse {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            declared_content_length: None,
        }
    }

    fn json(status: u16, value: &Value) -> Self {
        Self::new(status, serde_json::to_vec(value).expect("json"))
            .header("Content-Type", "application/json")
    }

    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    fn declared_length(mut self, length: usize) -> Self {
        self.declared_content_length = Some(length);
        self
    }
}

struct MockServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(handler: impl Fn(&CapturedRequest) -> MockResponse + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        listener.set_nonblocking(true).expect("nonblocking");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Ok(request) = read_request(stream.try_clone().expect("clone")) {
                            captured.lock().expect("requests").push(request.clone());
                            let response = handler(&request);
                            write_response(stream, response);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("requests").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_request(mut stream: TcpStream) -> std::io::Result<CapturedRequest> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8_192];
    let header_end = loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "request ended",
            ));
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let header_text = String::from_utf8_lossy(&bytes[..header_end]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    if headers
        .get("expect")
        .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"))
    {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        stream.flush()?;
    }
    if headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        let body = read_chunked_body(&mut stream, bytes[header_end..].to_vec())?;
        return Ok(CapturedRequest {
            method,
            path,
            headers,
            body,
        });
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    while bytes.len() < header_end + content_length {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    Ok(CapturedRequest {
        method,
        path,
        headers,
        body: bytes[header_end..].to_vec(),
    })
}

fn read_chunked_body(stream: &mut TcpStream, mut buffered: Vec<u8>) -> std::io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut buffer = [0_u8; 8_192];
    loop {
        let line_end = loop {
            if let Some(index) = buffered.windows(2).position(|window| window == b"\r\n") {
                break index;
            }
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "chunk size ended",
                ));
            }
            buffered.extend_from_slice(&buffer[..read]);
        };
        let size_text = String::from_utf8_lossy(&buffered[..line_end]);
        let size =
            usize::from_str_radix(size_text.split(';').next().unwrap_or_default().trim(), 16)
                .map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
                })?;
        buffered.drain(..line_end + 2);
        while buffered.len() < size + 2 {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "chunk data ended",
                ));
            }
            buffered.extend_from_slice(&buffer[..read]);
        }
        body.extend_from_slice(&buffered[..size]);
        if &buffered[size..size + 2] != b"\r\n" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "chunk missing terminator",
            ));
        }
        buffered.drain(..size + 2);
        if size == 0 {
            return Ok(body);
        }
    }
}

fn write_response(mut stream: TcpStream, response: MockResponse) {
    let mut headers = response.headers;
    headers.push((
        "Content-Length".to_owned(),
        response
            .declared_content_length
            .unwrap_or(response.body.len())
            .to_string(),
    ));
    headers.push(("Connection".to_owned(), "close".to_owned()));
    let mut bytes = format!("HTTP/1.1 {}\r\n", response.status).into_bytes();
    for (name, value) in headers {
        bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(&response.body);
    let _ = stream.write_all(&bytes);
    let _ = stream.flush();
}

fn gitea_config(base_url: &str) -> GiteaConfig {
    GiteaConfig::new(
        base_url,
        "gitea-secret-token",
        "alice",
        "orbitdesk",
        "sync/state.json",
    )
    .with_branch("feature/sync")
    .allow_insecure_http(true)
}

fn gitlab_config(base_url: &str) -> GitLabConfig {
    GitLabConfig::new(
        base_url,
        "gitlab-secret-token",
        "group/subgroup/project",
        "sync/state.json",
    )
    .with_branch("feature/sync")
    .allow_insecure_http(true)
}

fn gitee_config(base_url: &str) -> GiteeConfig {
    GiteeConfig::new(
        base_url,
        "gitee-secret-token",
        "alice",
        "orbitdesk",
        "sync/state.json",
    )
    .with_branch("feature/sync")
    .allow_insecure_http(true)
}

fn cnb_config(base_url: &str) -> CnbConfig {
    CnbConfig::new(
        base_url,
        "cnb-secret-token",
        "team/orbitdesk",
        "sync/state.json",
    )
    .with_branch("feature/sync")
    .allow_insecure_http(true)
}

fn gitea_file_response(bytes: &[u8], sha: &str) -> MockResponse {
    MockResponse::json(
        200,
        &json!({
            "content": STANDARD.encode(bytes),
            "encoding": "base64",
            "sha": sha,
            "size": bytes.len(),
        }),
    )
}

fn gitee_file_response(bytes: &[u8], sha: &str) -> MockResponse {
    MockResponse::json(
        200,
        &json!({
            "type": "file",
            "content": STANDARD.encode(bytes),
            "encoding": "base64",
            "sha": sha,
            "size": bytes.len(),
        }),
    )
}

fn cnb_file_response(bytes: &[u8], sha: &str) -> MockResponse {
    MockResponse::json(
        200,
        &json!({
            "type": "blob",
            "content": STANDARD.encode(bytes),
            "encoding": "base64",
            "sha": sha,
            "size": bytes.len(),
        }),
    )
}

fn gitlab_file_response(bytes: &[u8], last_commit_id: &str, blob_id: &str) -> MockResponse {
    MockResponse::json(
        200,
        &json!({
            "content": STANDARD.encode(bytes),
            "encoding": "base64",
            "last_commit_id": last_commit_id,
            "blob_id": blob_id,
            "size": bytes.len(),
        }),
    )
}

fn json_body(request: &CapturedRequest) -> Value {
    serde_json::from_slice(&request.body).expect("request json")
}

fn run_git(repository: &Path, arguments: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(repository)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("run git")
}

fn run_git_ok(repository: &Path, arguments: &[&str]) -> Vec<u8> {
    let output = run_git(repository, arguments);
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        arguments,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn initialize_cnb_repository(root: &Path) -> PathBuf {
    let seed = root.join("seed");
    fs::create_dir_all(&seed).expect("seed directory");
    run_git_ok(&seed, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(seed.join("README.md"), b"# OrbitDesk CNB test\n").expect("readme");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(seed.join("README.md"), fs::Permissions::from_mode(0o755))
            .expect("executable bit");
    }
    run_git_ok(&seed, &["add", "README.md"]);
    run_git_ok(
        &seed,
        &[
            "-c",
            "user.name=OrbitDesk Test",
            "-c",
            "user.email=orbitdesk@example.test",
            "commit",
            "--quiet",
            "-m",
            "initial commit",
        ],
    );
    let remote = root.join("remote.git");
    let seed_text = seed.to_string_lossy().into_owned();
    let remote_text = remote.to_string_lossy().into_owned();
    run_git_ok(
        root,
        &["clone", "--quiet", "--bare", &seed_text, &remote_text],
    );
    remote
}

fn git_branch_commit(repository: &Path, branch: &str) -> Option<String> {
    let reference = format!("refs/heads/{branch}");
    let output = run_git(repository, &["rev-parse", "--verify", &reference]);
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn git_file_at(repository: &Path, branch: &str, path: &str) -> Option<(Vec<u8>, String)> {
    let spec = format!("{branch}:{path}");
    let content = run_git(repository, &["show", &spec]);
    if !content.status.success() {
        return None;
    }
    let sha = run_git(repository, &["rev-parse", "--verify", &spec]);
    if !sha.status.success() {
        return None;
    }
    Some((
        content.stdout,
        String::from_utf8_lossy(&sha.stdout).trim().to_owned(),
    ))
}

fn pkt_line(payload: &[u8]) -> Vec<u8> {
    let mut line = format!("{:04x}", payload.len() + 4).into_bytes();
    line.extend_from_slice(payload);
    line
}

fn git_smart_advertisement(repository: &Path, service: &str) -> Result<Vec<u8>, String> {
    let command = if service == "git-upload-pack" {
        "upload-pack"
    } else {
        "receive-pack"
    };
    let output = Command::new("git")
        .arg(command)
        .arg("--stateless-rpc")
        .arg("--advertise-refs")
        .arg(repository)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut body = pkt_line(format!("# service={service}\n").as_bytes());
    body.extend_from_slice(b"0000");
    body.extend_from_slice(&output.stdout);
    Ok(body)
}

fn git_smart_rpc(repository: &Path, service: &str, request_body: &[u8]) -> Result<Vec<u8>, String> {
    let command = if service == "git-upload-pack" {
        "upload-pack"
    } else {
        "receive-pack"
    };
    let mut child = Command::new("git")
        .arg(command)
        .arg("--stateless-rpc")
        .arg(repository)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(request_body)
        .map_err(|error| error.to_string())?;
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(output.stdout)
}

fn assert_gitea_auth(request: &CapturedRequest, token: &str) {
    let expected = format!("token {token}");
    assert_eq!(
        request.headers.get("authorization").map(String::as_str),
        Some(expected.as_str())
    );
    assert!(!request.headers.contains_key("private-token"));
    assert!(!request.headers.contains_key("cookie"));
    assert!(!request.headers.contains_key("referer"));
}

fn assert_gitlab_auth(request: &CapturedRequest, token: &str) {
    assert_eq!(
        request.headers.get("private-token").map(String::as_str),
        Some(token)
    );
    assert!(!request.headers.contains_key("authorization"));
    assert!(!request.headers.contains_key("cookie"));
    assert!(!request.headers.contains_key("referer"));
}

fn assert_cnb_bearer_auth(request: &CapturedRequest, token: &str) {
    assert_eq!(
        request.headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {token}").as_str())
    );
    assert!(!request.headers.contains_key("cookie"));
    assert!(!request.headers.contains_key("referer"));
}

fn assert_cnb_basic_auth(request: &CapturedRequest, token: &str) {
    let expected = format!("Basic {}", STANDARD.encode(format!("cnb:{token}")));
    assert_eq!(
        request.headers.get("authorization").map(String::as_str),
        Some(expected.as_str())
    );
    assert!(!request.headers.contains_key("cookie"));
    assert!(!request.headers.contains_key("referer"));
}

#[test]
fn git_provider_configs_validate_paths_refs_urls_and_redact_tokens() {
    let gitea = gitea_config("https://gitea.example.com");
    assert_eq!(gitea.branch, "feature/sync");
    let debug = format!("{gitea:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&gitea.token));
    let client = GiteaClient::new(gitea.clone()).expect("gitea client");
    let client_debug = format!("{client:?}");
    assert!(!client_debug.contains(&gitea.token));

    let gitlab = gitlab_config("https://gitlab.example.com");
    let debug = format!("{gitlab:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&gitlab.token));
    let client = GitLabClient::new(gitlab.clone()).expect("gitlab client");
    let client_debug = format!("{client:?}");
    assert!(!client_debug.contains(&gitlab.token));

    let mut insecure = gitea.clone();
    insecure.endpoint = "http://gitea.example.com".to_owned();
    insecure.allow_insecure_http = false;
    assert!(matches!(
        GiteaClient::new(insecure),
        Err(RemoteSyncError::InvalidConfig(_))
    ));
    let mut insecure_lab = gitlab.clone();
    insecure_lab.endpoint = "http://gitlab.example.com".to_owned();
    insecure_lab.allow_insecure_http = false;
    assert!(matches!(
        GitLabClient::new(insecure_lab),
        Err(RemoteSyncError::InvalidConfig(_))
    ));

    for invalid_path in [
        "",
        "/absolute.json",
        "dir/../escape.json",
        "a//b.json",
        "trailing/",
        "back\\slash.json",
        "control\u{0007}.json",
        "dot/./file.json",
    ] {
        let mut config = gitea.clone();
        config.file_path = invalid_path.to_owned();
        assert!(matches!(
            GiteaClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    let mut long_path = gitea.clone();
    long_path.file_path = format!("{}.json", "x".repeat(1_020));
    assert!(matches!(
        GiteaClient::new(long_path),
        Err(RemoteSyncError::InvalidConfig(_))
    ));

    for invalid_branch in [
        "",
        "main branch",
        "release..next",
        "/main",
        "main/",
        "feature//sync",
        "feature/.hidden",
        "branch.lock",
        "@",
        "bad:ref",
        "bad~ref",
        "bad^ref",
        "line\nbreak",
    ] {
        let mut config = gitea.clone();
        config.branch = invalid_branch.to_owned();
        assert!(matches!(
            GiteaClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    let mut valid_branch = gitea.clone();
    valid_branch.branch = "release/2027.01".to_owned();
    assert!(GiteaClient::new(valid_branch).is_ok());

    for invalid_owner in ["", ".", "..", "a/b", "a\\b", "bad name"] {
        let mut config = gitea.clone();
        config.owner = invalid_owner.to_owned();
        assert!(matches!(
            GiteaClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    for invalid_project in [
        "",
        "/group/project",
        "group/project/",
        "group//project",
        "group/../project",
        "group\\project",
        "group project",
    ] {
        let mut config = gitlab.clone();
        config.project = invalid_project.to_owned();
        assert!(matches!(
            GitLabClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }

    let gitee = gitee_config("https://gitee.com");
    let debug = format!("{gitee:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&gitee.token));
    let client = GiteeClient::new(gitee.clone()).expect("gitee client");
    assert!(!format!("{client:?}").contains(&gitee.token));
    let mut insecure_gitee = gitee.clone();
    insecure_gitee.endpoint = "http://gitee.example.com".to_owned();
    insecure_gitee.allow_insecure_http = false;
    assert!(matches!(
        GiteeClient::new(insecure_gitee),
        Err(RemoteSyncError::InvalidConfig(_))
    ));
    for invalid_path in ["", "../escape.json", "a//b.json", "back\\slash.json"] {
        let mut config = gitee.clone();
        config.file_path = invalid_path.to_owned();
        assert!(matches!(
            GiteeClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    for invalid_branch in ["", "feature..bad", "bad branch", "/main", "bad:ref"] {
        let mut config = gitee.clone();
        config.branch = invalid_branch.to_owned();
        assert!(matches!(
            GiteeClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    for invalid_owner in ["", ".", "..", "a/b", "bad name"] {
        let mut config = gitee.clone();
        config.owner = invalid_owner.to_owned();
        assert!(matches!(
            GiteeClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }

    let cnb = cnb_config("https://cnb.cool");
    let debug = format!("{cnb:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&cnb.token));
    let client = CnbClient::new(cnb.clone()).expect("cnb client");
    assert!(!format!("{client:?}").contains(&cnb.token));
    let mut insecure_cnb = cnb.clone();
    insecure_cnb.endpoint = "http://cnb.example.com".to_owned();
    insecure_cnb.allow_insecure_http = false;
    assert!(matches!(
        CnbClient::new(insecure_cnb),
        Err(RemoteSyncError::InvalidConfig(_))
    ));
    for invalid_project in [
        "",
        "single",
        "/group/project",
        "group/project/",
        "group//project",
        "group/../project",
        "group\\project",
        "group project/repo",
    ] {
        let mut config = cnb.clone();
        config.project = invalid_project.to_owned();
        assert!(matches!(
            CnbClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    for invalid_path in ["", "/absolute.json", "dir/../escape.json", "a//b.json"] {
        let mut config = cnb.clone();
        config.file_path = invalid_path.to_owned();
        assert!(matches!(
            CnbClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
    for invalid_branch in ["", "bad branch", "release..next", "@", "bad~ref"] {
        let mut config = cnb.clone();
        config.branch = invalid_branch.to_owned();
        assert!(matches!(
            CnbClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }
}

#[tokio::test]
async fn gitea_connection_pull_create_update_and_conditional_lifecycle() {
    #[derive(Clone)]
    struct State {
        bytes: Option<Vec<u8>>,
        sha: String,
    }

    let state = Arc::new(Mutex::new(State {
        bytes: None,
        sha: "sha-1".to_owned(),
    }));
    let handler_state = Arc::clone(&state);
    let server = MockServer::start(move |request| {
        let mut state = handler_state.lock().expect("state");
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/v1/repos/alice/orbitdesk") => {
                assert_gitea_auth(request, "gitea-secret-token");
                MockResponse::json(200, &json!({"id": 1, "full_name": "alice/orbitdesk"}))
            }
            (
                "GET",
                "/api/v1/repos/alice/orbitdesk/contents/sync%2Fstate.json?ref=feature%2Fsync",
            ) => {
                assert_gitea_auth(request, "gitea-secret-token");
                match state.bytes.as_deref() {
                    Some(bytes) => gitea_file_response(bytes, &state.sha),
                    None => MockResponse::new(404, b"not found".to_vec()),
                }
            }
            ("POST", "/api/v1/repos/alice/orbitdesk/contents/sync%2Fstate.json") => {
                assert_gitea_auth(request, "gitea-secret-token");
                let body = json_body(request);
                assert_eq!(body["branch"], "feature/sync");
                assert_eq!(body["message"], "OrbitDesk encrypted sync");
                assert!(body.get("sha").is_none());
                let bytes = STANDARD
                    .decode(body["content"].as_str().expect("content"))
                    .expect("base64");
                state.bytes = Some(bytes);
                state.sha = "sha-1".to_owned();
                MockResponse::json(
                    201,
                    &json!({"content": {"sha": "sha-1"}, "commit": {"sha": "commit-1"}}),
                )
            }
            ("PUT", "/api/v1/repos/alice/orbitdesk/contents/sync%2Fstate.json") => {
                assert_gitea_auth(request, "gitea-secret-token");
                let body = json_body(request);
                assert_eq!(body["sha"], "sha-1");
                assert_eq!(body["branch"], "feature/sync");
                let bytes = STANDARD
                    .decode(body["content"].as_str().expect("content"))
                    .expect("base64");
                state.bytes = Some(bytes);
                state.sha = "sha-2".to_owned();
                MockResponse::json(200, &json!({"content": {"sha": "sha-2"}}))
            }
            _ => MockResponse::new(404, Vec::new()),
        }
    });
    let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");

    client.test_connection().await.expect("connection");
    assert!(client.pull().await.expect("missing pull").is_none());
    let created = client
        .push(b"payload-v1", PushCondition::Any)
        .await
        .expect("create");
    assert_eq!(created.etag.as_deref(), Some("sha-1"));
    assert_eq!(created.remote_id.as_deref(), Some("sha-1"));

    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"payload-v1");
    assert_eq!(pulled.etag.as_deref(), Some("sha-1"));
    assert_eq!(pulled.remote_id.as_deref(), Some("sha-1"));

    let updated = client
        .push(b"payload-v2", PushCondition::IfMatch("sha-1".to_owned()))
        .await
        .expect("update");
    assert_eq!(updated.etag.as_deref(), Some("sha-2"));
    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"payload-v2");

    let requests = server.requests();
    assert_eq!(requests.len(), 8);
    assert!(
        requests
            .iter()
            .all(|request| request.method != "PUT" || request.body.len() > 32)
    );
}

#[tokio::test]
async fn gitea_conditions_return_conflicts_without_writing() {
    let existing = MockServer::start(|request| match request.method.as_str() {
        "GET" => gitea_file_response(b"remote", "sha-current"),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GiteaClient::new(gitea_config(&existing.base_url())).expect("client");
    assert_eq!(
        client.push(b"local", PushCondition::IfNoneMatchStar).await,
        Err(RemoteSyncError::Conflict)
    );
    assert_eq!(
        client
            .push(b"local", PushCondition::IfMatch("sha-stale".to_owned()))
            .await,
        Err(RemoteSyncError::Conflict)
    );
    assert!(
        existing
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );

    for status in [409, 412] {
        let server = MockServer::start(move |request| match request.method.as_str() {
            "GET" => gitea_file_response(b"remote", "sha-current"),
            "PUT" => MockResponse::new(status, b"version changed".to_vec()),
            _ => MockResponse::new(500, Vec::new()),
        });
        let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
        assert_eq!(
            client
                .push(b"local", PushCondition::IfMatch("sha-current".to_owned()))
                .await,
            Err(RemoteSyncError::Conflict)
        );
    }
}

#[tokio::test]
async fn gitea_pull_maps_not_found_and_unauthorized_statuses() {
    let missing = MockServer::start(|_| MockResponse::new(404, Vec::new()));
    let client = GiteaClient::new(gitea_config(&missing.base_url())).expect("client");
    assert!(client.pull().await.expect("404").is_none());

    for status in [401, 403] {
        let server = MockServer::start(move |_| MockResponse::new(status, Vec::new()));
        let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
        assert_eq!(client.pull().await, Err(RemoteSyncError::Unauthorized));
    }

    let missing_meta = MockServer::start(|_| MockResponse::new(404, Vec::new()));
    let client = GiteaClient::new(gitea_config(&missing_meta.base_url())).expect("client");
    assert_eq!(
        client.test_connection().await,
        Err(RemoteSyncError::NotFound)
    );
    let denied_meta = MockServer::start(|_| MockResponse::new(403, Vec::new()));
    let client = GiteaClient::new(gitea_config(&denied_meta.base_url())).expect("client");
    assert_eq!(
        client.test_connection().await,
        Err(RemoteSyncError::Unauthorized)
    );
}

#[tokio::test]
async fn gitea_rejects_invalid_json_base64_encoding_and_missing_versions() {
    let invalid_payloads = [
        br#"{"#.to_vec(),
        br#"[]"#.to_vec(),
        br#"{"content":"YQ==","sha":"s"} trailing"#.to_vec(),
        serde_json::to_vec(&json!({"content": "not base64!", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ=", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YR==", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ==", "encoding": "utf-8", "sha": "s"}))
            .expect("json"),
        serde_json::to_vec(&json!({"content": "YQ=="})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ==", "sha": null})).expect("json"),
        serde_json::to_vec(&json!({"sha": "s"})).expect("json"),
    ];
    for body in invalid_payloads {
        let server = MockServer::start(move |_| MockResponse::new(200, body.clone()));
        let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
        let error = client.pull().await.expect_err("invalid payload");
        assert!(
            matches!(error, RemoteSyncError::InvalidPayload(_)),
            "unexpected error: {error:?}"
        );
    }
}

#[tokio::test]
async fn gitea_detects_truncation_size_limits_and_http_length_mismatch() {
    let truncated_flag = serde_json::to_vec(&json!({
        "content": "YQ==",
        "sha": "s",
        "truncated": true,
    }))
    .expect("json");
    {
        let server = MockServer::start(move |_| MockResponse::new(200, truncated_flag.clone()));
        let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
        assert_eq!(
            client.pull().await.expect_err("truncated flag"),
            RemoteSyncError::TruncatedContent
        );
    }
    let size_mismatch = serde_json::to_vec(&json!({
        "content": "aGVsbG8=",
        "sha": "s",
        "size": 4,
    }))
    .expect("json");
    let server = MockServer::start(move |_| MockResponse::new(200, size_mismatch.clone()));
    let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("size mismatch"),
        RemoteSyncError::TruncatedContent
    );

    let oversized = serde_json::to_vec(&json!({
        "content": "YQ==",
        "sha": "s",
        "size": MAX_SYNC_FILE_BYTES as u64 + 1,
    }))
    .expect("json");
    let server = MockServer::start(move |_| MockResponse::new(200, oversized.clone()));
    let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("declared size"),
        RemoteSyncError::PayloadTooLarge
    );

    let max_response = MAX_SYNC_FILE_BYTES
        .div_ceil(3)
        .saturating_mul(4)
        .saturating_add(64 * 1_024);
    let server = MockServer::start(move |_| {
        MockResponse::new(200, b"{}".to_vec()).declared_length(max_response + 1)
    });
    let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("response length"),
        RemoteSyncError::PayloadTooLarge
    );

    let truncated_http = br#"{"content":"YQ==","sha":"s"}"#.to_vec();
    let expected_length = truncated_http.len() + 12;
    let server = MockServer::start(move |_| {
        MockResponse::new(200, truncated_http.clone()).declared_length(expected_length)
    });
    let client = GiteaClient::new(gitea_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("truncated body"),
        RemoteSyncError::TruncatedContent
    );
}

#[tokio::test]
async fn gitea_redirects_strip_auth_cross_host_and_block_cross_host_writes() {
    let target = MockServer::start(|_| gitea_file_response(b"redirected", "sha-target"));
    let redirected_url = target.url("/redirected/state.json");
    let source = MockServer::start(move |request| {
        assert_gitea_auth(request, "gitea-secret-token");
        MockResponse::new(302, Vec::new()).header("Location", redirected_url.clone())
    });
    let client = GiteaClient::new(gitea_config(&source.base_url())).expect("client");
    let pulled = client.pull().await.expect("redirected pull").expect("file");
    assert_eq!(pulled.bytes, b"redirected");
    let target_requests = target.requests();
    assert_eq!(target_requests.len(), 1);
    assert!(!target_requests[0].headers.contains_key("authorization"));
    assert!(!target_requests[0].headers.contains_key("private-token"));
    assert!(!target_requests[0].headers.contains_key("cookie"));
    assert!(!target_requests[0].headers.contains_key("referer"));

    let write_target = MockServer::start(|_| MockResponse::json(200, &json!({"id": 1})));
    let target_url = write_target.url("/write-target");
    let source = MockServer::start(move |request| match request.method.as_str() {
        "GET" => MockResponse::new(404, Vec::new()),
        "POST" => MockResponse::new(307, Vec::new()).header("Location", target_url.clone()),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GiteaClient::new(gitea_config(&source.base_url())).expect("client");
    let error = client
        .push(b"payload", PushCondition::Any)
        .await
        .expect_err("write redirect");
    assert!(matches!(error, RemoteSyncError::UnsafeRedirect(_)));
    assert!(write_target.requests().is_empty());

    let connection_target = MockServer::start(|_| MockResponse::json(200, &json!({"id": 1})));
    let connection_url = connection_target.url("/metadata");
    let connection_source = MockServer::start(move |_| {
        MockResponse::new(307, Vec::new()).header("Location", connection_url.clone())
    });
    let client = GiteaClient::new(gitea_config(&connection_source.base_url())).expect("client");
    assert!(matches!(
        client.test_connection().await,
        Err(RemoteSyncError::UnsafeRedirect(_))
    ));
    assert!(connection_target.requests().is_empty());
}

#[tokio::test]
async fn gitea_redacts_configured_token_from_http_errors_and_validation() {
    let server = MockServer::start(|_| {
        MockResponse::new(
            500,
            b"upstream rejected gitea/secret+token and gitea%2Fsecret%2Btoken".to_vec(),
        )
    });
    let mut config = gitea_config(&server.base_url());
    config.token = "gitea/secret+token".to_owned();
    let client = GiteaClient::new(config.clone()).expect("client");
    let error = client.pull().await.expect_err("server error");
    let rendered = error.to_string();
    assert!(matches!(error, RemoteSyncError::Http { status: 500, .. }));
    assert!(!rendered.contains("gitea/secret+token"));
    assert!(!rendered.contains("gitea%2Fsecret%2Btoken"));
    assert!(rendered.contains("[REDACTED]"));
    assert!(!format!("{config:?}").contains("gitea/secret+token"));
    assert!(!format!("{client:?}").contains("gitea/secret+token"));

    let invalid_write = MockServer::start(|request| match request.method.as_str() {
        "GET" => MockResponse::new(404, Vec::new()),
        "POST" => MockResponse::new(201, b"{not-json".to_vec()),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GiteaClient::new(gitea_config(&invalid_write.base_url())).expect("client");
    assert!(matches!(
        client.push(b"payload", PushCondition::Any).await,
        Err(RemoteSyncError::InvalidPayload(_))
    ));
}

#[tokio::test]
async fn gitee_connection_pull_create_update_and_conditional_lifecycle() {
    #[derive(Clone)]
    struct State {
        bytes: Option<Vec<u8>>,
        sha: String,
    }

    let state = Arc::new(Mutex::new(State {
        bytes: None,
        sha: "sha-1".to_owned(),
    }));
    let handler_state = Arc::clone(&state);
    let server = MockServer::start(move |request| {
        let mut state = handler_state.lock().expect("state");
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/v5/repos/alice/orbitdesk?access_token=gitee-secret-token") => {
                MockResponse::json(200, &json!({"id": 1, "full_name": "alice/orbitdesk"}))
            }
            (
                "GET",
                "/api/v5/repos/alice/orbitdesk/contents/sync%2Fstate.json?access_token=gitee-secret-token&ref=feature%2Fsync",
            ) => {
                assert!(!request.headers.contains_key("authorization"));
                assert!(!request.headers.contains_key("private-token"));
                match state.bytes.as_deref() {
                    Some(bytes) => gitee_file_response(bytes, &state.sha),
                    None => MockResponse::new(404, Vec::new()),
                }
            }
            ("POST", "/api/v5/repos/alice/orbitdesk/contents/sync%2Fstate.json") => {
                assert_eq!(
                    request.headers.get("content-type").map(String::as_str),
                    Some("application/json")
                );
                let body = json_body(request);
                assert_eq!(body["access_token"].as_str(), Some("gitee-secret-token"));
                assert_eq!(body["message"].as_str(), Some("OrbitDesk encrypted sync"));
                assert_eq!(body["branch"].as_str(), Some("feature/sync"));
                assert!(body.get("sha").is_none());
                let bytes = STANDARD
                    .decode(body["content"].as_str().expect("content"))
                    .expect("base64");
                state.bytes = Some(bytes);
                state.sha = "sha-1".to_owned();
                MockResponse::json(
                    201,
                    &json!({"content": {"sha": "sha-1"}, "commit": {"sha": "commit-1"}}),
                )
            }
            ("PUT", "/api/v5/repos/alice/orbitdesk/contents/sync%2Fstate.json") => {
                let body = json_body(request);
                assert_eq!(body["access_token"].as_str(), Some("gitee-secret-token"));
                assert_eq!(body["sha"].as_str(), Some("sha-1"));
                assert_eq!(body["branch"].as_str(), Some("feature/sync"));
                let bytes = STANDARD
                    .decode(body["content"].as_str().expect("content"))
                    .expect("base64");
                state.bytes = Some(bytes);
                state.sha = "sha-2".to_owned();
                MockResponse::json(200, &json!({"content": {"sha": "sha-2"}}))
            }
            _ => MockResponse::new(404, Vec::new()),
        }
    });
    let client = GiteeClient::new(gitee_config(&server.base_url())).expect("client");

    client.test_connection().await.expect("connection");
    assert!(client.pull().await.expect("missing pull").is_none());
    let created = client
        .push(b"payload-v1", PushCondition::IfNoneMatchStar)
        .await
        .expect("create");
    assert_eq!(created.etag.as_deref(), Some("sha-1"));
    assert_eq!(created.remote_id.as_deref(), Some("sha-1"));

    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"payload-v1");
    assert_eq!(pulled.etag.as_deref(), Some("sha-1"));
    assert_eq!(
        client
            .push(b"stale", PushCondition::IfMatch("sha-old".to_owned()))
            .await,
        Err(RemoteSyncError::Conflict)
    );
    let updated = client
        .push(b"payload-v2", PushCondition::IfMatch("sha-1".to_owned()))
        .await
        .expect("update");
    assert_eq!(updated.etag.as_deref(), Some("sha-2"));
    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"payload-v2");
    assert_eq!(
        client
            .push(b"duplicate", PushCondition::IfNoneMatchStar)
            .await,
        Err(RemoteSyncError::Conflict)
    );

    let requests = server.requests();
    assert!(requests.iter().any(|request| request.method == "PUT"));
    assert!(
        requests
            .iter()
            .all(|request| !request.headers.contains_key("authorization"))
    );
    assert!(
        requests
            .iter()
            .filter(|request| request.method == "GET")
            .all(|request| request.path.contains("access_token=gitee-secret-token"))
    );
    assert!(
        requests
            .iter()
            .filter(|request| request.method != "GET")
            .all(|request| !request.path.contains("access_token"))
    );
}

#[tokio::test]
async fn gitee_handles_missing_array_payloads_errors_redirects_and_redaction() {
    let empty = MockServer::start(|_| MockResponse::json(200, &json!([])));
    let client = GiteeClient::new(gitee_config(&empty.base_url())).expect("client");
    assert!(client.pull().await.expect("empty array").is_none());

    let directory = MockServer::start(|_| {
        MockResponse::json(
            200,
            &json!([
                {"type": "file", "content": "YQ==", "sha": "a"},
                {"type": "file", "content": "Yg==", "sha": "b"}
            ]),
        )
    });
    let client = GiteeClient::new(gitee_config(&directory.base_url())).expect("client");
    assert!(matches!(
        client.pull().await,
        Err(RemoteSyncError::InvalidPayload(_))
    ));

    for status in [401, 403] {
        let server = MockServer::start(move |_| MockResponse::new(status, Vec::new()));
        let client = GiteeClient::new(gitee_config(&server.base_url())).expect("client");
        assert_eq!(client.pull().await, Err(RemoteSyncError::Unauthorized));
    }
    for status in [409, 412, 422] {
        let server = MockServer::start(move |request| match request.method.as_str() {
            "GET" => gitee_file_response(b"remote", "sha-current"),
            "PUT" => MockResponse::new(status, b"version changed".to_vec()),
            _ => MockResponse::new(500, Vec::new()),
        });
        let client = GiteeClient::new(gitee_config(&server.base_url())).expect("client");
        assert_eq!(
            client
                .push(b"local", PushCondition::IfMatch("sha-current".to_owned()))
                .await,
            Err(RemoteSyncError::Conflict)
        );
    }

    let invalid_payloads = [
        br#"{"#.to_vec(),
        serde_json::to_vec(&json!({"content": "not base64!", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ=="})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ==", "type": "dir", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({
            "content": "YQ==",
            "sha": "s",
            "size": MAX_SYNC_FILE_BYTES as u64 + 1
        }))
        .expect("json"),
    ];
    for body in invalid_payloads {
        let server = MockServer::start(move |_| MockResponse::new(200, body.clone()));
        let client = GiteeClient::new(gitee_config(&server.base_url())).expect("client");
        assert!(client.pull().await.is_err());
    }

    let target = MockServer::start(|_| gitee_file_response(b"redirected", "sha-target"));
    let redirected_url = target.url("/redirected/state.json");
    let source = MockServer::start(move |_| {
        MockResponse::new(302, Vec::new()).header("Location", redirected_url.clone())
    });
    let client = GiteeClient::new(gitee_config(&source.base_url())).expect("client");
    let pulled = client.pull().await.expect("redirected pull").expect("file");
    assert_eq!(pulled.bytes, b"redirected");
    let target_requests = target.requests();
    assert_eq!(target_requests.len(), 1);
    assert!(!target_requests[0].path.contains("access_token"));
    assert!(!target_requests[0].headers.contains_key("authorization"));

    let echoed = "gitee/secret+token";
    let server = MockServer::start(|_| {
        MockResponse::new(
            500,
            b"upstream echoed gitee/secret+token and gitee%2Fsecret%2Btoken".to_vec(),
        )
    });
    let mut config = gitee_config(&server.base_url());
    config.token = echoed.to_owned();
    let client = GiteeClient::new(config).expect("client");
    let error = client.pull().await.expect_err("server error");
    let rendered = error.to_string();
    assert!(!rendered.contains(echoed));
    assert!(!rendered.contains("gitee%2Fsecret%2Btoken"));
    assert!(rendered.contains("[REDACTED]"));
}

#[tokio::test]
async fn gitlab_connection_pull_create_update_and_conditional_lifecycle() {
    #[derive(Clone)]
    struct State {
        bytes: Option<Vec<u8>>,
        commit_id: String,
    }

    let state = Arc::new(Mutex::new(State {
        bytes: None,
        commit_id: "commit-1".to_owned(),
    }));
    let handler_state = Arc::clone(&state);
    let server = MockServer::start(move |request| {
        let mut state = handler_state.lock().expect("state");
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/v4/projects/group%2Fsubgroup%2Fproject") => {
                assert_gitlab_auth(request, "gitlab-secret-token");
                MockResponse::json(
                    200,
                    &json!({"id": 42, "path_with_namespace": "group/subgroup/project"}),
                )
            }
            (
                "GET",
                "/api/v4/projects/group%2Fsubgroup%2Fproject/repository/files/sync%2Fstate.json?ref=feature%2Fsync",
            ) => {
                assert_gitlab_auth(request, "gitlab-secret-token");
                match state.bytes.as_deref() {
                    Some(bytes) => gitlab_file_response(bytes, &state.commit_id, "blob-current"),
                    None => MockResponse::new(404, Vec::new()),
                }
            }
            (
                "POST",
                "/api/v4/projects/group%2Fsubgroup%2Fproject/repository/files/sync%2Fstate.json",
            ) => {
                assert_gitlab_auth(request, "gitlab-secret-token");
                let body = json_body(request);
                assert_eq!(body["branch"], "feature/sync");
                assert_eq!(body["commit_message"], "OrbitDesk encrypted sync");
                assert_eq!(body["encoding"], "base64");
                assert!(body.get("last_commit_id").is_none());
                state.bytes = Some(
                    STANDARD
                        .decode(body["content"].as_str().expect("content"))
                        .expect("base64"),
                );
                state.commit_id = "commit-1".to_owned();
                MockResponse::json(201, &json!({"commit_id": "commit-1", "blob_id": "blob-1"}))
            }
            (
                "PUT",
                "/api/v4/projects/group%2Fsubgroup%2Fproject/repository/files/sync%2Fstate.json",
            ) => {
                assert_gitlab_auth(request, "gitlab-secret-token");
                let body = json_body(request);
                assert_eq!(body["last_commit_id"], "commit-1");
                assert_eq!(body["encoding"], "base64");
                state.bytes = Some(
                    STANDARD
                        .decode(body["content"].as_str().expect("content"))
                        .expect("base64"),
                );
                state.commit_id = "commit-2".to_owned();
                MockResponse::json(200, &json!({"commit_id": "commit-2"}))
            }
            _ => MockResponse::new(404, Vec::new()),
        }
    });
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");

    client.test_connection().await.expect("connection");
    assert!(client.pull().await.expect("missing pull").is_none());
    let created = client
        .push(b"lab-v1", PushCondition::Any)
        .await
        .expect("create");
    assert_eq!(created.etag.as_deref(), Some("commit-1"));
    assert_eq!(created.remote_id.as_deref(), Some("commit-1"));

    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"lab-v1");
    assert_eq!(pulled.etag.as_deref(), Some("commit-1"));

    let updated = client
        .push(b"lab-v2", PushCondition::IfMatch("commit-1".to_owned()))
        .await
        .expect("update");
    assert_eq!(updated.etag.as_deref(), Some("commit-2"));
    let pulled = client.pull().await.expect("pull").expect("remote");
    assert_eq!(pulled.bytes, b"lab-v2");
    assert_eq!(server.requests().len(), 8);
}

#[tokio::test]
async fn gitlab_falls_back_to_blob_id_and_sends_it_as_last_commit_precondition() {
    let server = MockServer::start(|request| match request.method.as_str() {
        "GET" => MockResponse::json(
            200,
            &json!({
                "content": STANDARD.encode(b"blob-payload"),
                "blob_id": "blob-only",
                "size": b"blob-payload".len(),
            }),
        ),
        "PUT" => {
            let body = json_body(request);
            assert_eq!(body["last_commit_id"], "blob-only");
            MockResponse::json(200, &json!({"commit_id": "commit-after-blob"}))
        }
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
    let pulled = client.pull().await.expect("pull").expect("file");
    assert_eq!(pulled.bytes, b"blob-payload");
    assert_eq!(pulled.etag.as_deref(), Some("blob-only"));
    let updated = client
        .push(b"updated", PushCondition::IfMatch("blob-only".to_owned()))
        .await
        .expect("update");
    assert_eq!(updated.etag.as_deref(), Some("commit-after-blob"));
}

#[tokio::test]
async fn gitlab_conditions_return_conflicts_without_writing() {
    let existing = MockServer::start(|request| match request.method.as_str() {
        "GET" => gitlab_file_response(b"remote", "commit-current", "blob-current"),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GitLabClient::new(gitlab_config(&existing.base_url())).expect("client");
    assert_eq!(
        client.push(b"local", PushCondition::IfNoneMatchStar).await,
        Err(RemoteSyncError::Conflict)
    );
    assert_eq!(
        client
            .push(b"local", PushCondition::IfMatch("commit-stale".to_owned()))
            .await,
        Err(RemoteSyncError::Conflict)
    );
    assert!(
        existing
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );

    for status in [409, 412] {
        let server = MockServer::start(move |request| match request.method.as_str() {
            "GET" => gitlab_file_response(b"remote", "commit-current", "blob-current"),
            "PUT" => MockResponse::new(status, b"changed upstream".to_vec()),
            _ => MockResponse::new(500, Vec::new()),
        });
        let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
        assert_eq!(
            client
                .push(
                    b"local",
                    PushCondition::IfMatch("commit-current".to_owned())
                )
                .await,
            Err(RemoteSyncError::Conflict)
        );
    }
}

#[tokio::test]
async fn gitlab_pull_and_connection_map_not_found_and_auth_statuses() {
    let missing = MockServer::start(|_| MockResponse::new(404, Vec::new()));
    let client = GitLabClient::new(gitlab_config(&missing.base_url())).expect("client");
    assert!(client.pull().await.expect("404").is_none());
    assert_eq!(
        client.test_connection().await,
        Err(RemoteSyncError::NotFound)
    );

    for status in [401, 403] {
        let server = MockServer::start(move |_| MockResponse::new(status, Vec::new()));
        let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
        assert_eq!(client.pull().await, Err(RemoteSyncError::Unauthorized));
        assert_eq!(
            client.test_connection().await,
            Err(RemoteSyncError::Unauthorized)
        );
    }
}

#[tokio::test]
async fn gitlab_rejects_invalid_json_base64_encoding_and_versions() {
    let invalid_payloads = [
        br#"{"#.to_vec(),
        br#"{"content":"YQ==","last_commit_id":"commit","blob_id":"blob"} trailing"#.to_vec(),
        serde_json::to_vec(&json!({"content": "%%%", "last_commit_id": "commit"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YR==", "last_commit_id": "commit"})).expect("json"),
        serde_json::to_vec(&json!({
            "content": "YQ==",
            "encoding": "text",
            "last_commit_id": "commit",
        }))
        .expect("json"),
        serde_json::to_vec(&json!({"content": "YQ=="})).expect("json"),
        serde_json::to_vec(&json!({"last_commit_id": "commit"})).expect("json"),
    ];
    for body in invalid_payloads {
        let server = MockServer::start(move |_| MockResponse::new(200, body.clone()));
        let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
        assert!(matches!(
            client.pull().await,
            Err(RemoteSyncError::InvalidPayload(_))
        ));
    }
}

#[tokio::test]
async fn gitlab_detects_truncation_size_limits_and_http_length_mismatch() {
    let truncated_flag = serde_json::to_vec(&json!({
        "content": "YQ==",
        "last_commit_id": "commit",
        "truncated": true,
    }))
    .expect("json");
    let server = MockServer::start(move |_| MockResponse::new(200, truncated_flag.clone()));
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("truncated flag"),
        RemoteSyncError::TruncatedContent
    );

    let size_mismatch = serde_json::to_vec(&json!({
        "content": "aGVsbG8=",
        "last_commit_id": "commit",
        "size": 99,
    }))
    .expect("json");
    let server = MockServer::start(move |_| MockResponse::new(200, size_mismatch.clone()));
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("size mismatch"),
        RemoteSyncError::TruncatedContent
    );

    let oversized = serde_json::to_vec(&json!({
        "content": "YQ==",
        "last_commit_id": "commit",
        "size": MAX_SYNC_FILE_BYTES as u64 + 1,
    }))
    .expect("json");
    let server = MockServer::start(move |_| MockResponse::new(200, oversized.clone()));
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("declared size"),
        RemoteSyncError::PayloadTooLarge
    );

    let truncated_http = br#"{"content":"YQ==","last_commit_id":"commit"}"#.to_vec();
    let expected_length = truncated_http.len() + 9;
    let server = MockServer::start(move |_| {
        MockResponse::new(200, truncated_http.clone()).declared_length(expected_length)
    });
    let client = GitLabClient::new(gitlab_config(&server.base_url())).expect("client");
    assert_eq!(
        client.pull().await.expect_err("truncated body"),
        RemoteSyncError::TruncatedContent
    );
}

#[tokio::test]
async fn gitlab_redirects_strip_token_cross_host_and_block_cross_host_writes() {
    let target = MockServer::start(|_| {
        gitlab_file_response(b"gitlab-redirected", "commit-target", "blob-target")
    });
    let redirected_url = target.url("/redirected-file");
    let source = MockServer::start(move |request| {
        assert_gitlab_auth(request, "gitlab-secret-token");
        MockResponse::new(302, Vec::new()).header("Location", redirected_url.clone())
    });
    let client = GitLabClient::new(gitlab_config(&source.base_url())).expect("client");
    let pulled = client.pull().await.expect("redirected pull").expect("file");
    assert_eq!(pulled.bytes, b"gitlab-redirected");
    let target_requests = target.requests();
    assert_eq!(target_requests.len(), 1);
    assert!(!target_requests[0].headers.contains_key("private-token"));
    assert!(!target_requests[0].headers.contains_key("authorization"));
    assert!(!target_requests[0].headers.contains_key("cookie"));
    assert!(!target_requests[0].headers.contains_key("referer"));

    let write_target = MockServer::start(|_| MockResponse::json(200, &json!({"id": 1})));
    let target_url = write_target.url("/write-target");
    let source = MockServer::start(move |request| match request.method.as_str() {
        "GET" => MockResponse::new(404, Vec::new()),
        "POST" => MockResponse::new(307, Vec::new()).header("Location", target_url.clone()),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GitLabClient::new(gitlab_config(&source.base_url())).expect("client");
    assert!(matches!(
        client.push(b"payload", PushCondition::Any).await,
        Err(RemoteSyncError::UnsafeRedirect(_))
    ));
    assert!(write_target.requests().is_empty());

    let metadata_target = MockServer::start(|_| MockResponse::json(200, &json!({"id": 1})));
    let metadata_url = metadata_target.url("/metadata");
    let metadata_source = MockServer::start(move |_| {
        MockResponse::new(307, Vec::new()).header("Location", metadata_url.clone())
    });
    let client = GitLabClient::new(gitlab_config(&metadata_source.base_url())).expect("client");
    assert!(matches!(
        client.test_connection().await,
        Err(RemoteSyncError::UnsafeRedirect(_))
    ));
    assert!(metadata_target.requests().is_empty());
}

#[tokio::test]
async fn gitlab_redacts_configured_token_from_errors_and_invalid_write_responses() {
    let server = MockServer::start(|_| {
        MockResponse::new(
            500,
            b"denied gitlab/secret+token and gitlab%2Fsecret%2Btoken".to_vec(),
        )
    });
    let mut config = gitlab_config(&server.base_url());
    config.token = "gitlab/secret+token".to_owned();
    let client = GitLabClient::new(config.clone()).expect("client");
    let error = client.pull().await.expect_err("server error");
    let rendered = error.to_string();
    assert!(matches!(error, RemoteSyncError::Http { status: 500, .. }));
    assert!(!rendered.contains("gitlab/secret+token"));
    assert!(!rendered.contains("gitlab%2Fsecret%2Btoken"));
    assert!(rendered.contains("[REDACTED]"));
    assert!(!format!("{config:?}").contains("gitlab/secret+token"));
    assert!(!format!("{client:?}").contains("gitlab/secret+token"));

    let missing_version = MockServer::start(|request| match request.method.as_str() {
        "GET" => MockResponse::new(404, Vec::new()),
        "POST" => MockResponse::json(201, &json!({"file_path": "sync/state.json"})),
        _ => MockResponse::new(500, Vec::new()),
    });
    let client = GitLabClient::new(gitlab_config(&missing_version.base_url())).expect("client");
    assert!(matches!(
        client.push(b"payload", PushCondition::Any).await,
        Err(RemoteSyncError::InvalidPayload(_))
    ));
}

#[tokio::test]
async fn cnb_connection_pull_create_update_and_git_smart_http_lifecycle() {
    let temp = tempfile::tempdir().expect("tempdir");
    let remote = initialize_cnb_repository(temp.path());
    let initial_main = git_branch_commit(&remote, "main").expect("main branch");
    let repository = Arc::new(remote.clone());
    let handler_repo = Arc::clone(&repository);
    let server = MockServer::start(move |request| {
        let path = request.path.as_str();
        if path.starts_with("/team/orbitdesk.git/") {
            assert_cnb_basic_auth(request, "cnb-secret-token");
            return match (request.method.as_str(), path) {
                ("GET", "/team/orbitdesk.git/info/refs?service=git-upload-pack") => {
                    match git_smart_advertisement(&handler_repo, "git-upload-pack") {
                        Ok(body) => MockResponse::new(200, body).header(
                            "Content-Type",
                            "application/x-git-upload-pack-advertisement",
                        ),
                        Err(error) => MockResponse::new(500, error.into_bytes()),
                    }
                }
                ("GET", "/team/orbitdesk.git/info/refs?service=git-receive-pack") => {
                    match git_smart_advertisement(&handler_repo, "git-receive-pack") {
                        Ok(body) => MockResponse::new(200, body).header(
                            "Content-Type",
                            "application/x-git-receive-pack-advertisement",
                        ),
                        Err(error) => MockResponse::new(500, error.into_bytes()),
                    }
                }
                ("POST", "/team/orbitdesk.git/git-upload-pack") => {
                    match git_smart_rpc(&handler_repo, "git-upload-pack", &request.body) {
                        Ok(body) => MockResponse::new(200, body)
                            .header("Content-Type", "application/x-git-upload-pack-result"),
                        Err(error) => MockResponse::new(500, error.into_bytes()),
                    }
                }
                ("POST", "/team/orbitdesk.git/git-receive-pack") => {
                    match git_smart_rpc(&handler_repo, "git-receive-pack", &request.body) {
                        Ok(body) => MockResponse::new(200, body)
                            .header("Content-Type", "application/x-git-receive-pack-result"),
                        Err(error) => MockResponse::new(500, error.into_bytes()),
                    }
                }
                _ => MockResponse::new(
                    500,
                    format!("unexpected Git request {} {path}", request.method).into_bytes(),
                ),
            };
        }
        if path.starts_with("/team/orbitdesk/-/git/") {
            assert_cnb_bearer_auth(request, "cnb-secret-token");
        }
        if path == "/team/orbitdesk/-/git/head" {
            return MockResponse::json(200, &json!({"name": "main", "protected": false}));
        }
        if let Some(encoded_branch) = path.strip_prefix("/team/orbitdesk/-/git/branches/") {
            let branch = url::form_urlencoded::parse(format!("branch={encoded_branch}").as_bytes())
                .next()
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            return match git_branch_commit(&handler_repo, &branch) {
                Some(sha) => {
                    MockResponse::json(200, &json!({"name": branch, "commit": {"sha": sha}}))
                }
                None => MockResponse::new(404, Vec::new()),
            };
        }
        if let Some(remainder) = path.strip_prefix("/team/orbitdesk/-/git/contents/") {
            let (file_path, query) = remainder.split_once('?').unwrap_or((remainder, ""));
            let parsed = url::Url::parse(&format!("http://mock/?{query}")).expect("query url");
            let branch = parsed
                .query_pairs()
                .find(|(name, _)| name == "ref")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_else(|| "main".to_owned());
            return match git_file_at(&handler_repo, &branch, file_path) {
                Some((bytes, sha)) => cnb_file_response(&bytes, &sha),
                None => MockResponse::new(404, Vec::new()),
            };
        }
        MockResponse::new(
            500,
            format!("unexpected request {} {path}", request.method).into_bytes(),
        )
    });
    let client = CnbClient::new(cnb_config(&server.base_url())).expect("client");

    client.test_connection().await.expect("connection");
    assert!(client.pull().await.expect("missing branch").is_none());
    let created = client
        .push(b"payload-v1", PushCondition::IfNoneMatchStar)
        .await
        .expect("create branch and file");
    assert_eq!(created.etag.as_deref().map(str::len), Some(40));
    assert_eq!(created.remote_id.as_deref().map(str::len), Some(40));
    assert_ne!(created.etag, created.remote_id);
    assert_eq!(
        git_file_at(&remote, "feature/sync", "sync/state.json")
            .expect("created file")
            .0,
        b"payload-v1"
    );
    assert_eq!(
        String::from_utf8_lossy(&run_git_ok(&remote, &["rev-parse", "feature/sync^"])).trim(),
        initial_main
    );
    assert_eq!(
        git_branch_commit(&remote, "main").as_deref(),
        Some(initial_main.as_str())
    );
    #[cfg(unix)]
    assert!(
        String::from_utf8_lossy(&run_git_ok(
            &remote,
            &["ls-tree", "feature/sync", "README.md"]
        ))
        .starts_with("100755 blob ")
    );

    let pulled = client.pull().await.expect("pull").expect("remote file");
    assert_eq!(pulled.bytes, b"payload-v1");
    assert_eq!(pulled.etag, created.etag);
    let receive_posts_before = server
        .requests()
        .iter()
        .filter(|request| request.path == "/team/orbitdesk.git/git-receive-pack")
        .count();
    assert_eq!(
        client
            .push(b"stale", PushCondition::IfMatch("stale-sha".to_owned()))
            .await,
        Err(RemoteSyncError::Conflict)
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.path == "/team/orbitdesk.git/git-receive-pack")
            .count(),
        receive_posts_before
    );

    let updated = client
        .push(
            b"payload-v2",
            PushCondition::IfMatch(created.etag.clone().expect("etag")),
        )
        .await
        .expect("update");
    assert_ne!(updated.etag, created.etag);
    assert_ne!(updated.remote_id, created.remote_id);
    assert_eq!(
        git_file_at(&remote, "feature/sync", "sync/state.json")
            .expect("updated file")
            .0,
        b"payload-v2"
    );
    assert_eq!(
        String::from_utf8_lossy(&run_git_ok(&remote, &["rev-parse", "feature/sync^"])).trim(),
        created.remote_id.as_deref().expect("first commit")
    );
    #[cfg(unix)]
    assert!(
        String::from_utf8_lossy(&run_git_ok(
            &remote,
            &["ls-tree", "feature/sync", "README.md"]
        ))
        .starts_with("100755 blob ")
    );
    assert_eq!(
        client
            .push(b"duplicate", PushCondition::IfNoneMatchStar)
            .await,
        Err(RemoteSyncError::Conflict)
    );

    let requests = server.requests();
    assert!(
        requests
            .iter()
            .filter(|request| request.path.starts_with("/team/orbitdesk.git/"))
            .all(|request| request.headers.contains_key("authorization"))
    );
    assert!(
        requests
            .iter()
            .filter(|request| request.path.starts_with("/team/orbitdesk/-/git/"))
            .all(|request| {
                request.headers.get("authorization").map(String::as_str)
                    == Some("Bearer cnb-secret-token")
            })
    );
}

#[tokio::test]
async fn cnb_maps_api_and_git_auth_errors_payloads_redirects_and_redaction() {
    let restricted = MockServer::start(|_| MockResponse::new(403, Vec::new()));
    let client = CnbClient::new(cnb_config(&restricted.base_url())).expect("client");
    assert_eq!(client.pull().await, Err(RemoteSyncError::Unauthorized));
    let missing = MockServer::start(|_| MockResponse::new(404, Vec::new()));
    let client = CnbClient::new(cnb_config(&missing.base_url())).expect("client");
    assert_eq!(
        client.test_connection().await,
        Err(RemoteSyncError::NotFound)
    );

    let invalid_payloads = [
        br#"{"#.to_vec(),
        serde_json::to_vec(&json!({"content": "not base64!", "sha": "s"})).expect("json"),
        serde_json::to_vec(&json!({"content": "YQ=="})).expect("json"),
        serde_json::to_vec(&json!({
            "content": "YQ==",
            "sha": "s",
            "type": "tree"
        }))
        .expect("json"),
        serde_json::to_vec(&json!({
            "content": "YQ==",
            "sha": "s",
            "size": MAX_SYNC_FILE_BYTES as u64 + 1
        }))
        .expect("json"),
    ];
    for body in invalid_payloads {
        let server = MockServer::start(move |_| MockResponse::new(200, body.clone()));
        let client = CnbClient::new(cnb_config(&server.base_url())).expect("client");
        assert!(client.pull().await.is_err());
    }

    let target = MockServer::start(|_| cnb_file_response(b"redirected", "sha-target"));
    let redirected_url = target.url("/redirected/state.json");
    let source = MockServer::start(move |_| {
        MockResponse::new(302, Vec::new()).header("Location", redirected_url.clone())
    });
    let client = CnbClient::new(cnb_config(&source.base_url())).expect("client");
    let pulled = client.pull().await.expect("redirected pull").expect("file");
    assert_eq!(pulled.bytes, b"redirected");
    let target_requests = target.requests();
    assert_eq!(target_requests.len(), 1);
    assert!(!target_requests[0].headers.contains_key("authorization"));

    let echoed = "cnb/secret+token";
    let redaction = MockServer::start(|_| {
        MockResponse::new(
            500,
            b"upstream echoed cnb/secret+token and cnb%2Fsecret%2Btoken".to_vec(),
        )
    });
    let mut config = cnb_config(&redaction.base_url());
    config.token = echoed.to_owned();
    let client = CnbClient::new(config.clone()).expect("client");
    let error = client.pull().await.expect_err("server error");
    let rendered = error.to_string();
    assert!(!rendered.contains(echoed));
    assert!(!rendered.contains("cnb%2Fsecret%2Btoken"));
    assert!(rendered.contains("[REDACTED]"));
    assert!(!format!("{config:?}").contains(echoed));
    assert!(!format!("{client:?}").contains(echoed));

    let git_denied = MockServer::start(move |request| {
        if request.path.starts_with("/team/orbitdesk.git/") {
            assert_cnb_basic_auth(request, "cnb/secret+token");
            MockResponse::new(401, b"Unauthorized".to_vec())
        } else {
            assert_cnb_bearer_auth(request, "cnb/secret+token");
            MockResponse::new(404, Vec::new())
        }
    });
    let mut config = cnb_config(&git_denied.base_url());
    config.token = echoed.to_owned();
    let client = CnbClient::new(config).expect("client");
    let error = client
        .push(b"payload", PushCondition::Any)
        .await
        .expect_err("git auth failure");
    assert_eq!(error, RemoteSyncError::Unauthorized);
    let rendered = error.to_string();
    assert!(!rendered.contains(echoed));
    assert!(
        git_denied
            .requests()
            .iter()
            .any(|request| request.path.starts_with("/team/orbitdesk.git/"))
    );
}
