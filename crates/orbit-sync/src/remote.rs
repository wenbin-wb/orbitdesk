use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{ACCEPT, CONTENT_TYPE, ETAG, IF_MATCH, IF_NONE_MATCH, LOCATION, USER_AGENT};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::sync::MAX_SYNC_FILE_BYTES;

pub(crate) const MAX_REDIRECTS: usize = 5;
const GITHUB_API_VERSION: &str = "2022-11-28";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSyncObject {
    pub bytes: Vec<u8>,
    pub etag: Option<String>,
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushOutcome {
    pub etag: Option<String>,
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushCondition {
    Any,
    IfMatch(String),
    IfNoneMatchStar,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum RemoteSyncError {
    #[error("invalid sync provider configuration: {0}")]
    InvalidConfig(String),
    #[error("remote authentication failed")]
    Unauthorized,
    #[error("remote sync object was not found")]
    NotFound,
    #[error("remote sync conflict (HTTP 409/412)")]
    Conflict,
    #[error("remote sync object is too large")]
    PayloadTooLarge,
    #[error("remote sync response is truncated")]
    TruncatedContent,
    #[error("remote provider returned HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("remote redirect is unsafe: {0}")]
    UnsafeRedirect(String),
    #[error("remote transport failed: {0}")]
    Transport(String),
    #[error("remote payload is invalid: {0}")]
    InvalidPayload(String),
}

#[async_trait]
pub trait SyncProvider: Send + Sync {
    fn label(&self) -> &str;

    async fn test_connection(&self) -> Result<(), RemoteSyncError>;

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError>;

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError>;
}

#[derive(Clone, PartialEq, Eq)]
pub struct WebDavConfig {
    pub endpoint: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for WebDavConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebDavConfig")
            .field("endpoint", &self.endpoint)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl WebDavConfig {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            username: None,
            password: None,
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_basic_auth(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

pub struct WebDavClient {
    config: WebDavConfig,
    endpoint: Url,
    http: Client,
}

impl fmt::Debug for WebDavClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebDavClient")
            .field("endpoint", &self.endpoint)
            .field("username", &self.config.username)
            .field(
                "password",
                &self.config.password.as_ref().map(|_| "[REDACTED]"),
            )
            .finish_non_exhaustive()
    }
}

impl WebDavClient {
    pub fn new(config: WebDavConfig) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_remote_url(&config.endpoint, config.allow_insecure_http)?;
        if !(1..=300).contains(&config.timeout_secs) {
            return Err(RemoteSyncError::InvalidConfig(
                "timeout must be between 1 and 300 seconds".to_owned(),
            ));
        }
        if config.username.is_some() != config.password.is_some() {
            return Err(RemoteSyncError::InvalidConfig(
                "WebDAV basic auth requires both username and password".to_owned(),
            ));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        Ok(Self {
            config,
            endpoint,
            http,
        })
    }

    pub fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    fn request(
        &self,
        method: Method,
        url: Url,
        authenticate: bool,
        condition: Option<&PushCondition>,
    ) -> RequestBuilder {
        let mut request = self
            .http
            .request(method, url)
            .header(USER_AGENT, "OrbitDesk/0.1");
        if authenticate
            && let (Some(username), Some(password)) = (
                self.config.username.as_deref(),
                self.config.password.as_deref(),
            )
        {
            request = request.basic_auth(username, Some(password));
        }
        match condition {
            Some(PushCondition::IfMatch(etag)) => request = request.header(IF_MATCH, etag),
            Some(PushCondition::IfNoneMatchStar) => request = request.header(IF_NONE_MATCH, "*"),
            Some(PushCondition::Any) | None => {}
        }
        request
    }

    async fn send_following_redirects(
        &self,
        method: Method,
        allow_cross_origin: bool,
        condition: Option<&PushCondition>,
    ) -> Result<Response, RemoteSyncError> {
        let original_origin = origin_key(&self.endpoint);
        let mut current = self.endpoint.clone();
        for attempt in 0..=MAX_REDIRECTS {
            let same_origin = origin_key(&current) == original_origin;
            let response = self
                .request(method.clone(), current.clone(), same_origin, condition)
                .send()
                .await
                .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
            if !is_redirect(response.status()) {
                return Ok(response);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    RemoteSyncError::UnsafeRedirect("redirect has no Location header".to_owned())
                })?;
            let next = resolve_redirect(&current, location, self.config.allow_insecure_http)?;
            let next_origin = origin_key(&next);
            if !allow_cross_origin && next_origin != original_origin {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "cross-host redirect is not allowed for upload or connection test".to_owned(),
                ));
            }
            if attempt == MAX_REDIRECTS {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "too many redirects".to_owned(),
                ));
            }
            current = next;
        }
        Err(RemoteSyncError::UnsafeRedirect(
            "too many redirects".to_owned(),
        ))
    }

    async fn read_response(response: Response) -> Result<RemoteSyncObject, RemoteSyncError> {
        let status = response.status();
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match status {
            status if status.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(RemoteSyncError::Unauthorized);
            }
            StatusCode::NOT_FOUND => return Err(RemoteSyncError::NotFound),
            StatusCode::PRECONDITION_FAILED => return Err(RemoteSyncError::Conflict),
            _ => return Err(http_error(response).await),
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
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?
            .to_vec();
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        Ok(RemoteSyncObject {
            bytes,
            etag,
            remote_id: None,
        })
    }
}

#[async_trait]
impl SyncProvider for WebDavClient {
    fn label(&self) -> &str {
        "WebDAV"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .send_following_redirects(Method::HEAD, false, None)
            .await?;
        match response.status() {
            status
                if status.is_success()
                    || status == StatusCode::NOT_FOUND
                    || status == StatusCode::METHOD_NOT_ALLOWED =>
            {
                Ok(())
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(http_error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self
            .send_following_redirects(Method::GET, true, None)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Self::read_response(response).await.map(Some)
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let original_origin = origin_key(&self.endpoint);
        let mut current = self.endpoint.clone();
        let mut redirect_count = 0usize;
        let response = loop {
            let response = self
                .request(
                    Method::PUT,
                    current.clone(),
                    origin_key(&current) == original_origin,
                    Some(&condition),
                )
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(bytes.to_vec())
                .send()
                .await
                .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
            if !is_redirect(response.status()) {
                break response;
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    RemoteSyncError::UnsafeRedirect("redirect has no Location header".to_owned())
                })?;
            let next = resolve_redirect(&current, location, self.config.allow_insecure_http)?;
            if origin_key(&next) != original_origin {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "cross-host upload redirect is forbidden".to_owned(),
                ));
            }
            if redirect_count >= MAX_REDIRECTS {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "too many upload redirects".to_owned(),
                ));
            }
            redirect_count += 1;
            current = next;
        };
        let status = response.status();
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match status {
            status if status.is_success() => Ok(PushOutcome {
                etag,
                remote_id: None,
            }),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {
                Err(RemoteSyncError::Conflict)
            }
            _ => Err(http_error(response).await),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GitHubGistConfig {
    pub token: String,
    pub gist_id: Option<String>,
    pub filename: String,
    pub api_base: String,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for GitHubGistConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitHubGistConfig")
            .field("token", &"[REDACTED]")
            .field("gist_id", &self.gist_id)
            .field("filename", &self.filename)
            .field("api_base", &self.api_base)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl GitHubGistConfig {
    pub fn new(token: impl Into<String>, filename: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            gist_id: None,
            filename: filename.into(),
            api_base: "https://api.github.com".to_owned(),
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_gist_id(mut self, gist_id: impl Into<String>) -> Self {
        self.gist_id = Some(gist_id.into());
        self
    }

    pub fn with_api_base(mut self, api_base: impl Into<String>) -> Self {
        self.api_base = api_base.into();
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

pub struct GitHubGistClient {
    config: GitHubGistConfig,
    api_base: Url,
    http: Client,
}

impl fmt::Debug for GitHubGistClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitHubGistClient")
            .field("api_base", &self.api_base)
            .field("gist_id", &self.config.gist_id)
            .field("filename", &self.config.filename)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl GitHubGistClient {
    pub fn new(config: GitHubGistConfig) -> Result<Self, RemoteSyncError> {
        if config.token.trim().is_empty() {
            return Err(RemoteSyncError::InvalidConfig(
                "GitHub token is empty".to_owned(),
            ));
        }
        if config.filename.trim().is_empty()
            || config.filename.len() > 255
            || config.filename.contains(['/', '\\'])
            || config.filename.chars().any(char::is_control)
        {
            return Err(RemoteSyncError::InvalidConfig(
                "gist filename must be a safe basename".to_owned(),
            ));
        }
        if let Some(id) = &config.gist_id
            && (id.trim().is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
        {
            return Err(RemoteSyncError::InvalidConfig(
                "gist id is invalid".to_owned(),
            ));
        }
        if !(1..=300).contains(&config.timeout_secs) {
            return Err(RemoteSyncError::InvalidConfig(
                "timeout must be between 1 and 300 seconds".to_owned(),
            ));
        }
        let mut api_base = validate_remote_url(&config.api_base, config.allow_insecure_http)?;
        if !api_base.path().ends_with('/') {
            let path = format!("{}/", api_base.path().trim_end_matches('/'));
            api_base.set_path(&path);
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        Ok(Self {
            config,
            api_base,
            http,
        })
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        condition: Option<&PushCondition>,
    ) -> RequestBuilder {
        let url = self
            .api_base
            .join(path)
            .expect("validated GitHub API base and fixed relative path");
        let mut request = self
            .http
            .request(method, url)
            .bearer_auth(self.config.token.trim())
            .header(USER_AGENT, "OrbitDesk/0.1")
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", GITHUB_API_VERSION);
        match condition {
            Some(PushCondition::IfMatch(etag)) => request = request.header(IF_MATCH, etag),
            Some(PushCondition::IfNoneMatchStar) => request = request.header(IF_NONE_MATCH, "*"),
            _ => {}
        }
        request
    }

    fn gist_path(&self) -> Result<String, RemoteSyncError> {
        let id = self
            .config
            .gist_id
            .as_ref()
            .ok_or_else(|| RemoteSyncError::InvalidConfig("gist id is missing".to_owned()))?;
        Ok(format!("gists/{id}"))
    }
}

#[async_trait]
impl SyncProvider for GitHubGistClient {
    fn label(&self) -> &str {
        "GitHub Gist"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .request(Method::GET, "user", None)
            .send()
            .await
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        check_github_status(response).await
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let Some(_) = self.config.gist_id else {
            return Ok(None);
        };
        let response = self
            .request(Method::GET, &self.gist_path()?, None)
            .send()
            .await
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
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
            _ => return Err(http_error(response).await),
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_SYNC_FILE_BYTES as u64)
        {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let body = response
            .bytes()
            .await
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        if body.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let payload: GistResponse = serde_json::from_slice(&body)
            .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
        let file = payload
            .files
            .get(&self.config.filename)
            .ok_or(RemoteSyncError::NotFound)?;
        if file.truncated {
            return Err(RemoteSyncError::TruncatedContent);
        }
        let content = file.content.as_deref().ok_or(RemoteSyncError::NotFound)?;
        Ok(Some(RemoteSyncObject {
            bytes: content.as_bytes().to_vec(),
            etag,
            remote_id: Some(payload.id),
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
        let content = std::str::from_utf8(bytes)
            .map_err(|_| {
                RemoteSyncError::InvalidPayload("gist sync payload is not UTF-8".to_owned())
            })?
            .to_owned();
        let file_body = json!({
            "files": {
                self.config.filename.clone(): {
                    "content": content
                }
            }
        });
        let (method, path) = if self.config.gist_id.is_some() {
            match condition {
                PushCondition::IfNoneMatchStar => {
                    return Err(RemoteSyncError::Conflict);
                }
                _ => (Method::PATCH, self.gist_path()?),
            }
        } else {
            match condition {
                PushCondition::IfMatch(_) => {
                    return Err(RemoteSyncError::InvalidConfig(
                        "If-Match requires an existing gist id".to_owned(),
                    ));
                }
                _ => (Method::POST, "gists".to_owned()),
            }
        };
        let condition_for_request = (method == Method::PATCH).then_some(&condition);
        let body = if method == Method::POST {
            json!({
                "description": "OrbitDesk encrypted sync",
                "public": false,
                "files": {
                    self.config.filename.clone(): {
                        "content": std::str::from_utf8(bytes).unwrap_or_default()
                    }
                }
            })
        } else {
            file_body
        };
        let response = self
            .request(method, &path, condition_for_request)
            .json(&body)
            .send()
            .await
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        let status = response.status();
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match status {
            status if status.is_success() => {
                let body = response
                    .bytes()
                    .await
                    .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
                let parsed: GistWriteResponse = serde_json::from_slice(&body)
                    .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
                Ok(PushOutcome {
                    etag,
                    remote_id: Some(parsed.id),
                })
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {
                Err(RemoteSyncError::Conflict)
            }
            _ => Err(http_error(response).await),
        }
    }
}

#[derive(Debug, Deserialize)]
struct GistResponse {
    id: String,
    #[serde(default)]
    files: BTreeMap<String, GistFileResponse>,
}

#[derive(Debug, Deserialize)]
struct GistFileResponse {
    content: Option<String>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Debug, Deserialize)]
struct GistWriteResponse {
    id: String,
}

pub(crate) fn validate_remote_url(
    raw: &str,
    allow_insecure_http: bool,
) -> Result<Url, RemoteSyncError> {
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
    Ok(url)
}

pub(crate) fn resolve_redirect(
    current: &Url,
    location: &str,
    allow_insecure_http: bool,
) -> Result<Url, RemoteSyncError> {
    let next = current
        .join(location)
        .map_err(|error| RemoteSyncError::UnsafeRedirect(error.to_string()))?;
    match next.scheme() {
        "https" => {}
        "http" if allow_insecure_http => {}
        "http" => {
            return Err(RemoteSyncError::UnsafeRedirect(
                "redirect would use plain HTTP".to_owned(),
            ));
        }
        scheme => {
            return Err(RemoteSyncError::UnsafeRedirect(format!(
                "redirect uses unsupported scheme '{scheme}'"
            )));
        }
    }
    if current.scheme() == "https" && next.scheme() == "http" {
        return Err(RemoteSyncError::UnsafeRedirect(
            "HTTPS to HTTP redirect downgrade is forbidden".to_owned(),
        ));
    }
    if next.username() != "" || next.password().is_some() {
        return Err(RemoteSyncError::UnsafeRedirect(
            "redirect URL contains embedded credentials".to_owned(),
        ));
    }
    if next.host_str().is_none() {
        return Err(RemoteSyncError::UnsafeRedirect(
            "redirect URL has no host".to_owned(),
        ));
    }
    Ok(next)
}

pub(crate) fn origin_key(url: &Url) -> (String, String, Option<u16>) {
    (
        url.scheme().to_owned(),
        url.host_str().unwrap_or_default().to_ascii_lowercase(),
        url.port_or_known_default(),
    )
}

pub(crate) fn is_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

async fn check_github_status(response: Response) -> Result<(), RemoteSyncError> {
    match response.status() {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
        StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
        _ => Err(http_error(response).await),
    }
}

async fn http_error(response: Response) -> RemoteSyncError {
    let status = response.status();
    let body = response
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(2_000)
        .collect::<String>();
    RemoteSyncError::Http {
        status: status.as_u16(),
        body: redact_secrets(&body),
    }
}

pub(crate) fn redact_secrets(body: &str) -> String {
    let mut output = Vec::new();
    let mut redact_next = false;
    for word in body.split_whitespace() {
        if redact_next {
            output.push("[REDACTED]".to_owned());
            redact_next = false;
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if lower == "bearer" || lower == "token" {
            output.push(word.to_owned());
            redact_next = true;
        } else if ["ghp_", "gho_", "ghu_", "ghs_", "github_pat_"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            output.push("[REDACTED]".to_owned());
        } else {
            output.push(word.to_owned());
        }
    }
    output.join(" ")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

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
                            let request = read_request(stream.try_clone().expect("clone"));
                            if let Ok(request) = request {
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

        fn url(&self, path: &str) -> String {
            format!("http://{}{}", self.address, path)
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

    #[test]
    fn remote_urls_require_https_and_reject_embedded_secrets_or_queries() {
        assert!(validate_remote_url("https://sync.example/a", false).is_ok());
        assert!(validate_remote_url("http://sync.example/a", false).is_err());
        assert!(validate_remote_url("http://sync.example/a", true).is_ok());
        assert!(validate_remote_url("https://u:p@sync.example/a", false).is_err());
        assert!(validate_remote_url("https://sync.example/a?token=1", false).is_err());
        assert!(validate_remote_url("https://sync.example/a#x", false).is_err());
        assert!(validate_remote_url("file:///tmp/a", true).is_err());
    }

    #[test]
    fn redirects_forbid_https_downgrade_and_embedded_credentials() {
        let current = Url::parse("https://sync.example/a").expect("url");
        assert!(resolve_redirect(&current, "/b", true).is_ok());
        assert!(resolve_redirect(&current, "http://sync.example/b", true).is_err());
        assert!(resolve_redirect(&current, "https://u:p@sync.example/b", true).is_err());
        let plain = Url::parse("http://sync.example/a").expect("url");
        assert!(resolve_redirect(&plain, "http://sync.example/b", false).is_err());
        assert!(resolve_redirect(&plain, "http://sync.example/b", true).is_ok());
    }

    #[test]
    fn provider_configuration_and_error_debug_output_redact_secrets() {
        let webdav = WebDavConfig::new("https://sync.example/object")
            .with_basic_auth("alice", "webdav-secret");
        let debug = format!("{webdav:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("webdav-secret"));

        let gist = GitHubGistConfig::new("github-secret-token", "orbitdesk.sync");
        let debug = format!("{gist:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("github-secret-token"));
        assert!(!redact_secrets("Bearer abc.def ghp_12345").contains("abc.def"));
        assert!(!redact_secrets("Bearer abc.def ghp_12345").contains("ghp_12345"));
    }

    #[test]
    fn webdav_basic_auth_configuration_requires_both_fields() {
        let mut config = WebDavConfig::new("https://sync.example/object");
        config.username = Some("alice".to_owned());
        assert!(matches!(
            WebDavClient::new(config),
            Err(RemoteSyncError::InvalidConfig(_))
        ));
    }

    #[tokio::test]
    async fn webdav_follows_get_redirect_without_leaking_auth_cross_origin() {
        let target = MockServer::start(|request| {
            assert_eq!(request.method, "GET");
            MockResponse::new(200, b"remote-payload".to_vec()).header("ETag", "\"v2\"")
        });
        let target_url = target.url("/object");
        let source = MockServer::start({
            let target_url = target_url.clone();
            move |request| {
                assert_eq!(request.method, "GET");
                assert!(request.headers.contains_key("authorization"));
                MockResponse::new(302, Vec::new()).header("Location", target_url.clone())
            }
        });
        let client = WebDavClient::new(
            WebDavConfig::new(source.url("/start"))
                .with_basic_auth("alice", "secret")
                .allow_insecure_http(true),
        )
        .expect("client");
        let pulled = client.pull().await.expect("pull").expect("object");
        assert_eq!(pulled.bytes, b"remote-payload");
        assert_eq!(pulled.etag.as_deref(), Some("\"v2\""));
        let target_requests = target.requests();
        assert_eq!(target_requests.len(), 1);
        assert!(!target_requests[0].headers.contains_key("authorization"));
        assert!(!target_requests[0].headers.contains_key("cookie"));
        assert!(!target_requests[0].headers.contains_key("referer"));
    }

    #[tokio::test]
    async fn webdav_keeps_auth_for_same_origin_redirects() {
        let server = MockServer::start(|request| match request.path.as_str() {
            "/start" => MockResponse::new(302, Vec::new()).header("Location", "/object"),
            "/object" => {
                assert!(request.headers.contains_key("authorization"));
                MockResponse::new(200, b"same-origin".to_vec())
            }
            _ => MockResponse::new(404, Vec::new()),
        });
        let client = WebDavClient::new(
            WebDavConfig::new(server.url("/start"))
                .with_basic_auth("alice", "secret")
                .allow_insecure_http(true),
        )
        .expect("client");
        let pulled = client.pull().await.expect("pull").expect("object");
        assert_eq!(pulled.bytes, b"same-origin");
    }

    #[tokio::test]
    async fn webdav_rejects_cross_host_upload_redirect_and_maps_etag_conflicts() {
        let target = MockServer::start(|_| MockResponse::new(200, Vec::new()));
        let target_url = target.url("/target");
        let redirect = MockServer::start(move |_| {
            MockResponse::new(307, Vec::new()).header("Location", target_url.clone())
        });
        let client =
            WebDavClient::new(WebDavConfig::new(redirect.url("/object")).allow_insecure_http(true))
                .expect("client");
        let error = client
            .push(b"payload", PushCondition::IfNoneMatchStar)
            .await
            .expect_err("redirect");
        assert!(matches!(error, RemoteSyncError::UnsafeRedirect(_)));
        assert!(target.requests().is_empty());

        let conditional = MockServer::start(|request| {
            assert_eq!(request.method, "PUT");
            assert_eq!(
                request.headers.get("if-match").map(String::as_str),
                Some("\"v1\"")
            );
            MockResponse::new(412, b"conflict".to_vec())
        });
        let client = WebDavClient::new(
            WebDavConfig::new(conditional.url("/object")).allow_insecure_http(true),
        )
        .expect("client");
        let error = client
            .push(b"payload", PushCondition::IfMatch("\"v1\"".to_owned()))
            .await
            .expect_err("conflict");
        assert_eq!(error, RemoteSyncError::Conflict);
    }

    #[tokio::test]
    async fn gist_creates_reads_conditions_and_updates() {
        let server = MockServer::start(|request| {
            match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/user") => {
                assert_eq!(
                    request.headers.get("authorization").map(String::as_str),
                    Some("Bearer token-123")
                );
                MockResponse::new(200, br#"{"login":"alice"}"#.to_vec())
            }
            ("POST", "/gists") => {
                let body: Value = serde_json::from_slice(&request.body).expect("json");
                assert_eq!(body["public"], false);
                assert!(body["files"]["orbitdesk.sync"]["content"].is_string());
                MockResponse::new(
                    201,
                    br#"{"id":"gist-1"}"#.to_vec(),
                )
                .header("ETag", "\"g1\"")
            }
            ("GET", "/gists/gist-1") => MockResponse::new(
                200,
                br#"{"id":"gist-1","files":{"orbitdesk.sync":{"content":"remote-envelope","truncated":false}}}"#
                    .to_vec(),
            )
            .header("ETag", "\"g2\""),
            ("PATCH", "/gists/gist-1") => {
                assert_eq!(
                    request.headers.get("if-match").map(String::as_str),
                    Some("\"g2\"")
                );
                MockResponse::new(200, br#"{"id":"gist-1"}"#.to_vec())
                    .header("ETag", "\"g3\"")
            }
            _ => MockResponse::new(404, Vec::new()),
        }
        });

        let created = GitHubGistClient::new(
            GitHubGistConfig::new("token-123", "orbitdesk.sync")
                .with_api_base(server.url(""))
                .allow_insecure_http(true),
        )
        .expect("client");
        created.test_connection().await.expect("test");
        let push = created
            .push(b"{\"payload\":1}", PushCondition::Any)
            .await
            .expect("create");
        assert_eq!(push.remote_id.as_deref(), Some("gist-1"));
        assert_eq!(push.etag.as_deref(), Some("\"g1\""));

        let existing = GitHubGistClient::new(
            GitHubGistConfig::new("token-123", "orbitdesk.sync")
                .with_gist_id("gist-1")
                .with_api_base(server.url(""))
                .allow_insecure_http(true),
        )
        .expect("client");
        let pulled = existing.pull().await.expect("pull").expect("object");
        assert_eq!(pulled.bytes, b"remote-envelope");
        assert_eq!(pulled.remote_id.as_deref(), Some("gist-1"));
        let updated = existing
            .push(
                b"{\"payload\":2}",
                PushCondition::IfMatch("\"g2\"".to_owned()),
            )
            .await
            .expect("update");
        assert_eq!(updated.etag.as_deref(), Some("\"g3\""));
    }

    #[tokio::test]
    async fn webdav_four_oh_four_pull_is_none_and_unauthorized_is_distinct() {
        let not_found = MockServer::start(|_| MockResponse::new(404, b"missing".to_vec()));
        let client = WebDavClient::new(
            WebDavConfig::new(not_found.url("/object")).allow_insecure_http(true),
        )
        .expect("client");
        assert!(client.pull().await.expect("pull").is_none());

        let unauthorized = MockServer::start(|_| MockResponse::new(401, b"denied".to_vec()));
        let client = WebDavClient::new(
            WebDavConfig::new(unauthorized.url("/object")).allow_insecure_http(true),
        )
        .expect("client");
        assert_eq!(
            client.pull().await.expect_err("unauthorized"),
            RemoteSyncError::Unauthorized
        );
    }

    use serde_json::Value;
}
