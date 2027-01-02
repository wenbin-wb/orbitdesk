use std::fmt;
use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, ETAG, IF_MATCH, IF_NONE_MATCH, USER_AGENT};
use reqwest::{Client, Method, Response, StatusCode};
use sha2::{Digest, Sha256};
use url::Url;

use crate::remote::{PushCondition, PushOutcome, RemoteSyncError, RemoteSyncObject, SyncProvider};
use crate::sync::MAX_SYNC_FILE_BYTES;

const AWS_ALGORITHM: &str = "AWS4-HMAC-SHA256";
const AWS_SERVICE: &str = "s3";
const AWS_REQUEST: &str = "aws4_request";

#[derive(Clone, PartialEq, Eq)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub key: String,
    pub access_key: String,
    pub secret_key: String,
    pub path_style: bool,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for S3Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("key", &self.key)
            .field("access_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .field("path_style", &self.path_style)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl S3Config {
    pub fn new(
        endpoint: impl Into<String>,
        region: impl Into<String>,
        bucket: impl Into<String>,
        key: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            region: region.into(),
            bucket: bucket.into(),
            key: key.into(),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            path_style: false,
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_path_style(mut self, path_style: bool) -> Self {
        self.path_style = path_style;
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

pub struct S3Client {
    config: S3Config,
    endpoint: Url,
    object_url: Url,
    http: Client,
}

impl fmt::Debug for S3Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("S3Client")
            .field("endpoint", &self.endpoint)
            .field("object_url", &self.object_url)
            .field("region", &self.config.region)
            .field("access_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl S3Client {
    pub fn new(config: S3Config) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_endpoint(&config.endpoint, config.allow_insecure_http)?;
        validate_region(&config.region)?;
        validate_bucket(&config.bucket)?;
        validate_key(&config.key)?;
        if config.access_key.trim().is_empty()
            || config.access_key.len() > 4_096
            || config.secret_key.trim().is_empty()
            || config.secret_key.len() > 4_096
        {
            return Err(RemoteSyncError::InvalidConfig(
                "S3 access key and secret key are required".to_owned(),
            ));
        }
        if !(1..=300).contains(&config.timeout_secs) {
            return Err(RemoteSyncError::InvalidConfig(
                "timeout must be between 1 and 300 seconds".to_owned(),
            ));
        }
        let object_url = build_object_url(&endpoint, &config)?;
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        Ok(Self {
            config,
            endpoint,
            object_url,
            http,
        })
    }

    fn signed_request(
        &self,
        method: Method,
        body: &[u8],
        condition: Option<&PushCondition>,
        now: SystemTime,
    ) -> Result<reqwest::RequestBuilder, RemoteSyncError> {
        let payload_hash = hex_lower(&Sha256::digest(body));
        let (amz_date, date) = aws_timestamp(now);
        let host = host_header(&self.object_url);
        let mut headers = vec![
            ("host".to_owned(), host),
            ("x-amz-content-sha256".to_owned(), payload_hash.clone()),
            ("x-amz-date".to_owned(), amz_date.clone()),
        ];
        match condition {
            Some(PushCondition::IfMatch(etag)) => {
                headers.push(("if-match".to_owned(), etag.clone()));
            }
            Some(PushCondition::IfNoneMatchStar) => {
                headers.push(("if-none-match".to_owned(), "*".to_owned()));
            }
            Some(PushCondition::Any) | None => {}
        }
        headers.sort_by(|left, right| left.0.cmp(&right.0));
        let signed_headers = headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let canonical_headers = headers
            .iter()
            .map(|(name, value)| format!("{name}:{}\n", collapse_spaces(value)))
            .collect::<String>();
        let canonical_uri = self.object_url.path();
        let canonical_request = format!(
            "{}\n{}\n\n{}\n{}\n{}",
            method.as_str(),
            canonical_uri,
            canonical_headers,
            signed_headers,
            payload_hash
        );
        let scope = format!(
            "{date}/{}/{AWS_SERVICE}/{AWS_REQUEST}",
            self.config.region.trim()
        );
        let string_to_sign = format!(
            "{AWS_ALGORITHM}\n{amz_date}\n{scope}\n{}",
            hex_lower(&Sha256::digest(canonical_request.as_bytes()))
        );
        let signing_key = derive_signing_key(
            self.config.secret_key.trim().as_bytes(),
            date.as_bytes(),
            self.config.region.trim().as_bytes(),
            AWS_SERVICE.as_bytes(),
        );
        let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
        let authorization = format!(
            "{AWS_ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.config.access_key.trim()
        );
        let mut request = self
            .http
            .request(method, self.object_url.clone())
            .header(USER_AGENT, "OrbitDesk/0.1")
            .header("x-amz-content-sha256", payload_hash)
            .header("x-amz-date", amz_date)
            .header(AUTHORIZATION, authorization);
        if !body.is_empty() {
            request = request
                .header(CONTENT_LENGTH, body.len())
                .body(body.to_vec());
        }
        match condition {
            Some(PushCondition::IfMatch(etag)) => {
                request = request.header(IF_MATCH, etag);
            }
            Some(PushCondition::IfNoneMatchStar) => {
                request = request.header(IF_NONE_MATCH, "*");
            }
            Some(PushCondition::Any) | None => {}
        }
        Ok(request)
    }

    async fn send(
        &self,
        method: Method,
        body: &[u8],
        condition: Option<&PushCondition>,
    ) -> Result<Response, RemoteSyncError> {
        self.signed_request(method, body, condition, SystemTime::now())?
            .send()
            .await
            .map_err(|error| RemoteSyncError::Transport(self.redact(&error.to_string())))
    }

    fn redact(&self, text: &str) -> String {
        redact_secrets(text, &self.config.access_key, &self.config.secret_key)
    }

    async fn error(&self, response: Response) -> RemoteSyncError {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let body = body.chars().take(2_000).collect::<String>();
        RemoteSyncError::Http {
            status: status.as_u16(),
            body: self.redact(&body),
        }
    }
}

#[async_trait]
impl SyncProvider for S3Client {
    fn label(&self) -> &str {
        "S3-compatible"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self.send(Method::HEAD, &[], None).await?;
        match response.status() {
            status if status.is_success() || status == StatusCode::NOT_FOUND => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self.send(Method::GET, &[], None).await?;
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match response.status() {
            status if status.is_success() => {}
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(RemoteSyncError::Unauthorized);
            }
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {
                return Err(RemoteSyncError::Conflict);
            }
            _ => return Err(self.error(response).await),
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_SYNC_FILE_BYTES as u64)
        {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| RemoteSyncError::Transport(self.redact(&error.to_string())))?
            .to_vec();
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        Ok(Some(RemoteSyncObject {
            bytes,
            etag,
            remote_id: None,
        }))
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let response = self.send(Method::PUT, bytes, Some(&condition)).await?;
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match response.status() {
            status if status.is_success() => Ok(PushOutcome {
                etag,
                remote_id: None,
            }),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {
                Err(RemoteSyncError::Conflict)
            }
            StatusCode::PAYLOAD_TOO_LARGE => Err(RemoteSyncError::PayloadTooLarge),
            _ => Err(self.error(response).await),
        }
    }
}

fn validate_endpoint(raw: &str, allow_insecure_http: bool) -> Result<Url, RemoteSyncError> {
    let url = Url::parse(raw.trim())
        .map_err(|error| RemoteSyncError::InvalidConfig(error.to_string()))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_insecure_http => {}
        "http" => {
            return Err(RemoteSyncError::InvalidConfig(
                "remote HTTP requires explicit opt-in".to_owned(),
            ));
        }
        scheme => {
            return Err(RemoteSyncError::InvalidConfig(format!(
                "unsupported URL scheme '{scheme}'"
            )));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RemoteSyncError::InvalidConfig(
            "URL must not contain embedded credentials".to_owned(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(RemoteSyncError::InvalidConfig(
            "URL must not contain a query or fragment".to_owned(),
        ));
    }
    if url.host_str().is_none() {
        return Err(RemoteSyncError::InvalidConfig("URL has no host".to_owned()));
    }
    if !url.path().bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~')
    }) {
        return Err(RemoteSyncError::InvalidConfig(
            "endpoint path contains unsupported characters".to_owned(),
        ));
    }
    Ok(url)
}

fn validate_region(region: &str) -> Result<(), RemoteSyncError> {
    let region = region.trim();
    let valid = !region.is_empty()
        && region.len() <= 64
        && region
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "S3 region is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn validate_bucket(bucket: &str) -> Result<(), RemoteSyncError> {
    let bucket = bucket.trim();
    let valid = (1..=255).contains(&bucket.len())
        && bucket
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        && !bucket.starts_with(['.', '-'])
        && !bucket.ends_with(['.', '-'])
        && !bucket.contains("..");
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "S3 bucket name is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), RemoteSyncError> {
    let valid = !key.trim().is_empty()
        && key.len() <= 1_024
        && !key.starts_with('/')
        && !key.chars().any(char::is_control)
        && !key
            .split('/')
            .any(|segment| segment == "." || segment == "..");
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "S3 object key is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn build_object_url(endpoint: &Url, config: &S3Config) -> Result<Url, RemoteSyncError> {
    let host = endpoint
        .host_str()
        .ok_or_else(|| RemoteSyncError::InvalidConfig("URL has no host".to_owned()))?;
    let bracketed_host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let authority_host = if config.path_style {
        bracketed_host
    } else {
        if host.parse::<IpAddr>().is_ok() {
            return Err(RemoteSyncError::InvalidConfig(
                "virtual-hosted S3 URLs require a DNS hostname; enable path_style for IP endpoints"
                    .to_owned(),
            ));
        }
        format!("{}.{}", config.bucket.trim(), bracketed_host)
    };
    let authority = match endpoint.port() {
        Some(port) => format!("{authority_host}:{port}"),
        None => authority_host,
    };
    let base_path = endpoint.path().trim_end_matches('/');
    let encoded_key = aws_encode(config.key.trim().as_bytes(), false);
    let path = if config.path_style {
        format!(
            "{base_path}/{}/{}",
            aws_encode(config.bucket.trim().as_bytes(), true),
            encoded_key
        )
    } else {
        format!("{base_path}/{encoded_key}")
    };
    let raw = format!("{}://{authority}{path}", endpoint.scheme());
    Url::parse(&raw).map_err(|error| RemoteSyncError::InvalidConfig(error.to_string()))
}

fn host_header(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

fn aws_encode(bytes: &[u8], encode_slash: bool) -> String {
    let mut encoded = String::with_capacity(bytes.len());
    for byte in bytes {
        if byte.is_ascii_alphanumeric()
            || matches!(*byte, b'-' | b'_' | b'.' | b'~')
            || (!encode_slash && *byte == b'/')
        {
            encoded.push(char::from(*byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn collapse_spaces(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn derive_signing_key(secret: &[u8], date: &[u8], region: &[u8], service: &[u8]) -> [u8; 32] {
    let date_key = hmac_sha256(
        format!("AWS4{}", String::from_utf8_lossy(secret)).as_bytes(),
        date,
    );
    let region_key = hmac_sha256(&date_key, region);
    let service_key = hmac_sha256(&region_key, service);
    hmac_sha256(&service_key, AWS_REQUEST.as_bytes())
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut normalized = [0_u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        normalized[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0x36_u8; BLOCK_SIZE];
    let mut outer_pad = [0x5c_u8; BLOCK_SIZE];
    for index in 0..BLOCK_SIZE {
        inner_pad[index] ^= normalized[index];
        outer_pad[index] ^= normalized[index];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

fn aws_timestamp(now: SystemTime) -> (String, String) {
    let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    let date = format!("{year:04}{month:02}{day:02}");
    (format!("{date}T{hour:02}{minute:02}{second:02}Z"), date)
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month as u32, day as u32)
}

fn redact_secrets(text: &str, access_key: &str, secret_key: &str) -> String {
    let mut sanitized = text.to_owned();
    for secret in [access_key.trim(), secret_key.trim()] {
        if !secret.is_empty() {
            sanitized = sanitized.replace(secret, "[REDACTED]");
        }
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    use super::*;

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
    }

    impl MockResponse {
        fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
            Self {
                status,
                headers: Vec::new(),
                body: body.into(),
            }
        }

        fn header(mut self, name: &str, value: impl Into<String>) -> Self {
            self.headers.push((name.to_owned(), value.into()));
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
        fn start(
            handler: impl Fn(&CapturedRequest) -> MockResponse + Send + Sync + 'static,
        ) -> Self {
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
                                write_response(stream, handler(&request));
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

        fn url(&self) -> String {
            format!("http://{}", self.address)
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
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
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

    fn write_response(mut stream: TcpStream, response: MockResponse) {
        let mut headers = response.headers;
        headers.push(("Content-Length".to_owned(), response.body.len().to_string()));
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

    fn make_client(server: &MockServer) -> S3Client {
        S3Client::new(
            S3Config::new(
                server.url(),
                "us-east-1",
                "orbit-bucket",
                "sync/state.json",
                "AKIATESTKEY",
                "super-secret-key",
            )
            .with_path_style(true)
            .allow_insecure_http(true),
        )
        .expect("client")
    }

    #[test]
    fn hmac_matches_rfc_4231_vector_and_debug_redacts_keys() {
        let digest = hmac_sha256(&[0x0b; 20], b"Hi There");
        assert_eq!(
            hex_lower(&digest),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        let config = S3Config::new(
            "https://s3.example",
            "us-east-1",
            "bucket",
            "key",
            "AKIA-ACCESS",
            "TOP-SECRET",
        );
        let debug = format!("{config:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("AKIA-ACCESS"));
        assert!(!debug.contains("TOP-SECRET"));
    }

    #[test]
    fn configuration_validates_url_credentials_and_object_paths() {
        assert!(
            S3Client::new(S3Config::new(
                "http://s3.example",
                "us-east-1",
                "bucket",
                "key",
                "access",
                "secret",
            ))
            .is_err()
        );
        assert!(
            S3Client::new(S3Config::new(
                "https://u:p@s3.example",
                "us-east-1",
                "bucket",
                "key",
                "access",
                "secret",
            ))
            .is_err()
        );
        assert!(
            S3Client::new(S3Config::new(
                "https://s3.example",
                "us-east-1",
                "bucket",
                "../escape",
                "access",
                "secret",
            ))
            .is_err()
        );
        let virtual_hosted = S3Client::new(S3Config::new(
            "https://s3.example/base",
            "us-east-1",
            "orbit-bucket",
            "folder/state file.json",
            "access",
            "secret",
        ))
        .expect("virtual hosted");
        assert_eq!(
            virtual_hosted.object_url.as_str(),
            "https://orbit-bucket.s3.example/base/folder/state%20file.json"
        );
        assert_eq!(
            host_header(&virtual_hosted.object_url),
            "orbit-bucket.s3.example"
        );
    }

    #[tokio::test]
    async fn test_connection_pull_and_conditional_push_sign_requests() {
        let server = MockServer::start(|request| match request.method.as_str() {
            "HEAD" => MockResponse::new(200, Vec::new()).header("ETag", "\"v1\""),
            "GET" => {
                if request.path == "/orbit-bucket/sync/state.json" {
                    MockResponse::new(200, b"remote-state".to_vec()).header("ETag", "\"v1\"")
                } else {
                    MockResponse::new(404, Vec::new())
                }
            }
            "PUT" => MockResponse::new(200, Vec::new()).header("ETag", "\"v2\""),
            _ => MockResponse::new(405, Vec::new()),
        });
        let client = make_client(&server);
        client.test_connection().await.expect("test");
        let object = client.pull().await.expect("pull").expect("object");
        assert_eq!(object.bytes, b"remote-state");
        assert_eq!(object.etag.as_deref(), Some("\"v1\""));
        let pushed = client
            .push(b"new-state", PushCondition::IfMatch("\"v1\"".to_owned()))
            .await
            .expect("push");
        assert_eq!(pushed.etag.as_deref(), Some("\"v2\""));

        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        for request in &requests {
            let authorization = request
                .headers
                .get("authorization")
                .expect("authorization header");
            assert!(authorization.starts_with("AWS4-HMAC-SHA256 Credential=AKIATESTKEY/"));
            assert!(authorization.contains("/us-east-1/s3/aws4_request"));
            assert!(authorization.contains("SignedHeaders="));
            assert!(authorization.contains("host"));
            assert!(authorization.contains("x-amz-content-sha256"));
            assert!(authorization.contains("x-amz-date"));
            assert!(request.headers.contains_key("x-amz-content-sha256"));
            assert!(request.headers.contains_key("x-amz-date"));
        }
        assert_eq!(requests[2].method, "PUT");
        assert_eq!(requests[2].path, "/orbit-bucket/sync/state.json");
        assert_eq!(
            requests[2].headers.get("if-match").map(String::as_str),
            Some("\"v1\"")
        );
        assert_eq!(requests[2].body, b"new-state");
    }

    #[tokio::test]
    async fn maps_not_found_unauthorized_and_conditional_conflicts() {
        let server = MockServer::start(|request| match request.method.as_str() {
            "GET" => MockResponse::new(404, Vec::new()),
            "PUT" if request.headers.contains_key("if-none-match") => {
                MockResponse::new(412, b"precondition failed".to_vec())
            }
            "PUT" => MockResponse::new(403, b"denied AKIATESTKEY super-secret-key".to_vec()),
            _ => MockResponse::new(401, Vec::new()),
        });
        let client = make_client(&server);
        assert_eq!(client.pull().await.expect("pull"), None);
        assert!(matches!(
            client
                .push(b"payload", PushCondition::IfNoneMatchStar)
                .await,
            Err(RemoteSyncError::Conflict)
        ));
        let error = client
            .push(b"payload", PushCondition::Any)
            .await
            .expect_err("unauthorized");
        assert!(matches!(error, RemoteSyncError::Unauthorized));

        let server = MockServer::start(|_| MockResponse::new(403, b"denied".to_vec()));
        let client = make_client(&server);
        assert!(matches!(
            client.test_connection().await,
            Err(RemoteSyncError::Unauthorized)
        ));
    }
}
