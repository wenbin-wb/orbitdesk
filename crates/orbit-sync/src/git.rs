use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ETAG, LOCATION, USER_AGENT};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::remote::{
    MAX_REDIRECTS, PushCondition, PushOutcome, RemoteSyncError, RemoteSyncObject, SyncProvider,
    is_redirect, origin_key, redact_secrets, resolve_redirect, validate_remote_url,
};
use crate::sync::MAX_SYNC_FILE_BYTES;

pub const DEFAULT_GIT_BRANCH: &str = "main";

const MAX_GIT_CONFIG_VALUE_BYTES: usize = 1_024;
const MAX_GIT_IDENTIFIER_BYTES: usize = 100;
const MAX_GIT_PROJECT_BYTES: usize = 512;
const MAX_GIT_TOKEN_BYTES: usize = 4_096;
const MAX_GIT_VERSION_BYTES: usize = 512;
const MAX_GIT_RESPONSE_BYTES: usize = MAX_SYNC_FILE_BYTES
    .div_ceil(3)
    .saturating_mul(4)
    .saturating_add(64 * 1_024);
const GIT_COMMIT_MESSAGE: &str = "OrbitDesk encrypted sync";
const CNB_GIT_USERNAME: &str = "cnb";
static TEMPORARY_REPOSITORY_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, PartialEq, Eq)]
pub struct GiteaConfig {
    pub endpoint: String,
    pub token: String,
    pub owner: String,
    pub repo: String,
    pub file_path: String,
    pub branch: String,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for GiteaConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GiteaConfig")
            .field("endpoint", &self.endpoint)
            .field("token", &"[REDACTED]")
            .field("owner", &self.owner)
            .field("repo", &self.repo)
            .field("file_path", &self.file_path)
            .field("branch", &self.branch)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl GiteaConfig {
    pub fn new(
        endpoint: impl Into<String>,
        token: impl Into<String>,
        owner: impl Into<String>,
        repo: impl Into<String>,
        file_path: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: token.into(),
            owner: owner.into(),
            repo: repo.into(),
            file_path: file_path.into(),
            branch: DEFAULT_GIT_BRANCH.to_owned(),
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_branch(mut self, branch: impl Into<String>) -> Self {
        self.branch = branch.into();
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GitLabConfig {
    pub endpoint: String,
    pub token: String,
    pub project: String,
    pub file_path: String,
    pub branch: String,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for GitLabConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitLabConfig")
            .field("endpoint", &self.endpoint)
            .field("token", &"[REDACTED]")
            .field("project", &self.project)
            .field("file_path", &self.file_path)
            .field("branch", &self.branch)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl GitLabConfig {
    pub fn new(
        endpoint: impl Into<String>,
        token: impl Into<String>,
        project: impl Into<String>,
        file_path: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: token.into(),
            project: project.into(),
            file_path: file_path.into(),
            branch: DEFAULT_GIT_BRANCH.to_owned(),
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_branch(mut self, branch: impl Into<String>) -> Self {
        self.branch = branch.into();
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

#[derive(Clone, Copy)]
enum GitAuth {
    None,
    Gitea,
    GitLab,
    CnbApi,
}

impl GitAuth {
    fn apply(self, request: RequestBuilder, token: &str) -> RequestBuilder {
        match self {
            Self::None => request,
            Self::Gitea => request.header(AUTHORIZATION, format!("token {}", token.trim())),
            Self::GitLab => request.header("PRIVATE-TOKEN", token.trim()),
            Self::CnbApi => request.header(AUTHORIZATION, format!("Bearer {}", token.trim())),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RedirectPolicy {
    PullMayChangeOrigin,
    SameOriginOnly,
}

struct GitHttp {
    endpoint: Url,
    api_base: String,
    token: String,
    auth: GitAuth,
    allow_insecure_http: bool,
    http: Client,
}

impl GitHttp {
    fn new(
        endpoint: Url,
        token: &str,
        allow_insecure_http: bool,
        timeout_secs: u64,
        api_prefix: &str,
        auth: GitAuth,
    ) -> Result<Self, RemoteSyncError> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(|error| RemoteSyncError::Transport(error.to_string()))?;
        Ok(Self {
            api_base: format!("{}{api_prefix}", endpoint.as_str().trim_end_matches('/')),
            endpoint,
            token: token.to_owned(),
            auth,
            allow_insecure_http,
            http,
        })
    }

    fn url(
        &self,
        relative_path: &str,
        query: Option<(&str, &str)>,
    ) -> Result<Url, RemoteSyncError> {
        let mut raw = format!(
            "{}/{}",
            self.api_base,
            relative_path.trim_start_matches('/')
        );
        if let Some((name, value)) = query {
            raw.push('?');
            raw.push_str(name);
            raw.push('=');
            raw.push_str(value);
        }
        Url::parse(&raw).map_err(|error| RemoteSyncError::InvalidConfig(error.to_string()))
    }

    fn url_with_query(
        &self,
        relative_path: &str,
        query: &[(&str, &str)],
    ) -> Result<Url, RemoteSyncError> {
        let raw = format!(
            "{}/{}",
            self.api_base,
            relative_path.trim_start_matches('/')
        );
        let mut url =
            Url::parse(&raw).map_err(|error| RemoteSyncError::InvalidConfig(error.to_string()))?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        Ok(url)
    }

    fn request(
        &self,
        method: Method,
        url: Url,
        authenticate: bool,
        body: Option<&[u8]>,
    ) -> RequestBuilder {
        let mut request = self
            .http
            .request(method, url)
            .header(USER_AGENT, "OrbitDesk/0.1")
            .header(ACCEPT, "application/json");
        if authenticate {
            request = self.auth.apply(request, &self.token);
        }
        if let Some(body) = body {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_vec());
        }
        request
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<&[u8]>,
        redirect_policy: RedirectPolicy,
    ) -> Result<Response, RemoteSyncError> {
        self.send_building(url, redirect_policy, |current, authenticate| {
            self.request(method.clone(), current.clone(), authenticate, body)
        })
        .await
    }

    async fn send_building(
        &self,
        url: Url,
        redirect_policy: RedirectPolicy,
        build: impl Fn(&Url, bool) -> RequestBuilder,
    ) -> Result<Response, RemoteSyncError> {
        let configured_origin = origin_key(&self.endpoint);
        let mut current = url;
        let mut redirect_count = 0_usize;
        loop {
            let same_origin = origin_key(&current) == configured_origin;
            let response = build(&current, same_origin)
                .send()
                .await
                .map_err(|error| self.transport_error(error))?;
            if !is_redirect(response.status()) {
                return Ok(response);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
                .ok_or_else(|| {
                    RemoteSyncError::UnsafeRedirect("redirect has no Location header".to_owned())
                })?;
            let next = resolve_redirect(&current, &location, self.allow_insecure_http)?;
            if redirect_policy == RedirectPolicy::SameOriginOnly
                && origin_key(&next) != configured_origin
            {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "cross-host redirect is not allowed for Git writes or connection tests"
                        .to_owned(),
                ));
            }
            if redirect_count >= MAX_REDIRECTS {
                return Err(RemoteSyncError::UnsafeRedirect(
                    "too many redirects".to_owned(),
                ));
            }
            redirect_count += 1;
            current = next;
        }
    }

    async fn read_success_body(&self, mut response: Response) -> Result<Vec<u8>, RemoteSyncError> {
        let expected_length = response.content_length();
        if expected_length.is_some_and(|length| length > MAX_GIT_RESPONSE_BYTES as u64) {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let initial_capacity = expected_length
            .and_then(|length| usize::try_from(length).ok())
            .unwrap_or(0)
            .min(64 * 1_024);
        let mut bytes = Vec::with_capacity(initial_capacity);
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len().saturating_add(chunk.len()) > MAX_GIT_RESPONSE_BYTES {
                        return Err(RemoteSyncError::PayloadTooLarge);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    if expected_length.is_some_and(|length| {
                        bytes.len() < usize::try_from(length).unwrap_or(usize::MAX)
                    }) {
                        return Err(RemoteSyncError::TruncatedContent);
                    }
                    return Err(self.transport_error(error));
                }
            }
        }
        if expected_length.is_some_and(|length| bytes.len() < length as usize) {
            return Err(RemoteSyncError::TruncatedContent);
        }
        Ok(bytes)
    }

    async fn response_error(&self, response: Response) -> RemoteSyncError {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let body = self.redact(&body).chars().take(2_000).collect::<String>();
        RemoteSyncError::Http {
            status: status.as_u16(),
            body,
        }
    }

    fn transport_error(&self, error: reqwest::Error) -> RemoteSyncError {
        RemoteSyncError::Transport(self.redact(&error.to_string()))
    }

    fn redact(&self, text: &str) -> String {
        let token = self.token.trim();
        let mut redacted = text.replace(token, "[REDACTED]");
        let encoded = percent_encode(token.as_bytes());
        if encoded != token {
            redacted = redacted.replace(&encoded, "[REDACTED]");
        }
        redact_secrets(&redacted)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GiteeConfig {
    pub endpoint: String,
    pub token: String,
    pub owner: String,
    pub repo: String,
    pub file_path: String,
    pub branch: String,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for GiteeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GiteeConfig")
            .field("endpoint", &self.endpoint)
            .field("token", &"[REDACTED]")
            .field("owner", &self.owner)
            .field("repo", &self.repo)
            .field("file_path", &self.file_path)
            .field("branch", &self.branch)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl GiteeConfig {
    pub fn new(
        endpoint: impl Into<String>,
        token: impl Into<String>,
        owner: impl Into<String>,
        repo: impl Into<String>,
        file_path: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: token.into(),
            owner: owner.into(),
            repo: repo.into(),
            file_path: file_path.into(),
            branch: DEFAULT_GIT_BRANCH.to_owned(),
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_branch(mut self, branch: impl Into<String>) -> Self {
        self.branch = branch.into();
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

pub struct GiteeClient {
    config: GiteeConfig,
    http: GitHttp,
}

impl fmt::Debug for GiteeClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GiteeClient")
            .field("endpoint", &self.http.endpoint)
            .field("owner", &self.config.owner)
            .field("repo", &self.config.repo)
            .field("file_path", &self.config.file_path)
            .field("branch", &self.config.branch)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl GiteeClient {
    pub fn new(config: GiteeConfig) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_remote_url(&config.endpoint, config.allow_insecure_http)?;
        validate_token(&config.token)?;
        validate_identifier("Gitee owner", &config.owner, MAX_GIT_IDENTIFIER_BYTES)?;
        validate_identifier("Gitee repository", &config.repo, MAX_GIT_IDENTIFIER_BYTES)?;
        validate_file_path(&config.file_path)?;
        validate_branch(&config.branch)?;
        validate_timeout(config.timeout_secs)?;
        let http = GitHttp::new(
            endpoint,
            &config.token,
            config.allow_insecure_http,
            config.timeout_secs,
            "/api/v5",
            GitAuth::None,
        )?;
        Ok(Self { config, http })
    }

    fn metadata_url(&self) -> Result<Url, RemoteSyncError> {
        let owner = percent_encode(self.config.owner.as_bytes());
        let repo = percent_encode(self.config.repo.as_bytes());
        self.http.url_with_query(
            &format!("repos/{owner}/{repo}"),
            &[("access_token", self.config.token.trim())],
        )
    }

    fn contents_url(&self, include_ref: bool) -> Result<Url, RemoteSyncError> {
        let owner = percent_encode(self.config.owner.as_bytes());
        let repo = percent_encode(self.config.repo.as_bytes());
        let file_path = percent_encode(self.config.file_path.as_bytes());
        let query = if include_ref {
            vec![
                ("access_token", self.config.token.trim()),
                ("ref", self.config.branch.as_str()),
            ]
        } else {
            Vec::new()
        };
        self.http.url_with_query(
            &format!("repos/{owner}/{repo}/contents/{file_path}"),
            &query,
        )
    }

    async fn existing_file(&self) -> Result<Option<GiteeRemoteFile>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_gitee_file(&body, false)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

#[async_trait]
impl SyncProvider for GiteeClient {
    fn label(&self) -> &str {
        "Gitee"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.metadata_url()?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                Ok(parse_gitee_file(&body, true)?.map(|file| RemoteSyncObject {
                    bytes: file.bytes.unwrap_or_default(),
                    etag: Some(file.version.clone()),
                    remote_id: Some(file.version),
                }))
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let existing = match &condition {
            PushCondition::IfNoneMatchStar => {
                if self.existing_file().await?.is_some() {
                    return Err(RemoteSyncError::Conflict);
                }
                None
            }
            PushCondition::Any => self.existing_file().await?,
            PushCondition::IfMatch(expected) => {
                let Some(existing) = self.existing_file().await? else {
                    return Err(RemoteSyncError::Conflict);
                };
                if existing.version != *expected {
                    return Err(RemoteSyncError::Conflict);
                }
                Some(existing)
            }
        };
        let encoded = STANDARD.encode(bytes);
        let mut body = json!({
            "access_token": self.config.token.trim(),
            "content": encoded,
            "message": GIT_COMMIT_MESSAGE,
            "branch": self.config.branch,
        });
        let method = if let Some(existing) = &existing {
            body["sha"] = Value::String(existing.version.clone());
            Method::PUT
        } else {
            Method::POST
        };
        let encoded_body = serde_json::to_vec(&body)
            .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
        let response = self
            .http
            .send(
                method,
                self.contents_url(false)?,
                Some(encoded_body.as_slice()),
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let etag = response
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let body = self.http.read_success_body(response).await?;
                let version = parse_gitee_write_version(&body, etag.as_deref())?;
                Ok(PushOutcome {
                    etag: Some(version.clone()),
                    remote_id: Some(version),
                })
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::CONFLICT
            | StatusCode::PRECONDITION_FAILED
            | StatusCode::UNPROCESSABLE_ENTITY => Err(RemoteSyncError::Conflict),
            StatusCode::PAYLOAD_TOO_LARGE => Err(RemoteSyncError::PayloadTooLarge),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

pub struct GiteaClient {
    config: GiteaConfig,
    http: GitHttp,
}

impl fmt::Debug for GiteaClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GiteaClient")
            .field("endpoint", &self.http.endpoint)
            .field("owner", &self.config.owner)
            .field("repo", &self.config.repo)
            .field("file_path", &self.config.file_path)
            .field("branch", &self.config.branch)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl GiteaClient {
    pub fn new(config: GiteaConfig) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_remote_url(&config.endpoint, config.allow_insecure_http)?;
        validate_token(&config.token)?;
        validate_identifier("Gitea owner", &config.owner, MAX_GIT_IDENTIFIER_BYTES)?;
        validate_identifier("Gitea repository", &config.repo, MAX_GIT_IDENTIFIER_BYTES)?;
        validate_file_path(&config.file_path)?;
        validate_branch(&config.branch)?;
        validate_timeout(config.timeout_secs)?;
        let http = GitHttp::new(
            endpoint,
            &config.token,
            config.allow_insecure_http,
            config.timeout_secs,
            "/api/v1",
            GitAuth::Gitea,
        )?;
        Ok(Self { config, http })
    }

    fn metadata_url(&self) -> Result<Url, RemoteSyncError> {
        let owner = percent_encode(self.config.owner.as_bytes());
        let repo = percent_encode(self.config.repo.as_bytes());
        self.http.url(&format!("repos/{owner}/{repo}"), None)
    }

    fn contents_url(&self, include_ref: bool) -> Result<Url, RemoteSyncError> {
        let owner = percent_encode(self.config.owner.as_bytes());
        let repo = percent_encode(self.config.repo.as_bytes());
        let file_path = percent_encode(self.config.file_path.as_bytes());
        let branch = percent_encode(self.config.branch.as_bytes());
        let path = format!("repos/{owner}/{repo}/contents/{file_path}");
        self.http
            .url(&path, include_ref.then_some(("ref", branch.as_str())))
    }

    async fn existing_file(&self) -> Result<Option<GiteaRemoteFile>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_gitea_file(&body, false).map(Some)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

#[async_trait]
impl SyncProvider for GiteaClient {
    fn label(&self) -> &str {
        "Gitea"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.metadata_url()?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                let file = parse_gitea_file(&body, true)?;
                Ok(Some(RemoteSyncObject {
                    bytes: file.bytes.unwrap_or_default(),
                    etag: Some(file.version.clone()),
                    remote_id: Some(file.version),
                }))
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let existing = match &condition {
            PushCondition::IfNoneMatchStar => {
                if self.existing_file().await?.is_some() {
                    return Err(RemoteSyncError::Conflict);
                }
                None
            }
            PushCondition::Any => self.existing_file().await?,
            PushCondition::IfMatch(expected) => {
                let Some(existing) = self.existing_file().await? else {
                    return Err(RemoteSyncError::Conflict);
                };
                if existing.version != *expected {
                    return Err(RemoteSyncError::Conflict);
                }
                Some(existing)
            }
        };
        let mut body = json!({
            "branch": self.config.branch,
            "content": STANDARD.encode(bytes),
            "message": GIT_COMMIT_MESSAGE,
        });
        let method = if let Some(existing) = existing {
            body["sha"] = Value::String(existing.version);
            Method::PUT
        } else {
            Method::POST
        };
        let encoded_body = serde_json::to_vec(&body)
            .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
        let response = self
            .http
            .send(
                method,
                self.contents_url(false)?,
                Some(&encoded_body),
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let etag = response
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let body = self.http.read_success_body(response).await?;
                let version = parse_gitea_write_version(&body, etag.as_deref())?;
                Ok(PushOutcome {
                    etag: Some(version.clone()),
                    remote_id: Some(version),
                })
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED => {
                Err(RemoteSyncError::Conflict)
            }
            StatusCode::PAYLOAD_TOO_LARGE => Err(RemoteSyncError::PayloadTooLarge),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

pub struct GitLabClient {
    config: GitLabConfig,
    http: GitHttp,
}

impl fmt::Debug for GitLabClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitLabClient")
            .field("endpoint", &self.http.endpoint)
            .field("project", &self.config.project)
            .field("file_path", &self.config.file_path)
            .field("branch", &self.config.branch)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl GitLabClient {
    pub fn new(config: GitLabConfig) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_remote_url(&config.endpoint, config.allow_insecure_http)?;
        validate_token(&config.token)?;
        validate_project(&config.project)?;
        validate_file_path(&config.file_path)?;
        validate_branch(&config.branch)?;
        validate_timeout(config.timeout_secs)?;
        let http = GitHttp::new(
            endpoint,
            &config.token,
            config.allow_insecure_http,
            config.timeout_secs,
            "/api/v4",
            GitAuth::GitLab,
        )?;
        Ok(Self { config, http })
    }

    fn metadata_url(&self) -> Result<Url, RemoteSyncError> {
        let project = percent_encode(self.config.project.as_bytes());
        self.http.url(&format!("projects/{project}"), None)
    }

    fn file_url(&self, include_ref: bool) -> Result<Url, RemoteSyncError> {
        let project = percent_encode(self.config.project.as_bytes());
        let file_path = percent_encode(self.config.file_path.as_bytes());
        let branch = percent_encode(self.config.branch.as_bytes());
        let path = format!("projects/{project}/repository/files/{file_path}");
        self.http
            .url(&path, include_ref.then_some(("ref", branch.as_str())))
    }

    async fn existing_file(&self) -> Result<Option<GitLabRemoteFile>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.file_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_gitlab_file(&body, false).map(Some)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

#[async_trait]
impl SyncProvider for GitLabClient {
    fn label(&self) -> &str {
        "GitLab"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.metadata_url()?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.file_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                let file = parse_gitlab_file(&body, true)?;
                let version = file
                    .last_commit_id
                    .clone()
                    .unwrap_or_else(|| file.version.clone());
                Ok(Some(RemoteSyncObject {
                    bytes: file.bytes.unwrap_or_default(),
                    etag: Some(version.clone()),
                    remote_id: Some(version),
                }))
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let existing = match &condition {
            PushCondition::IfNoneMatchStar => {
                if self.existing_file().await?.is_some() {
                    return Err(RemoteSyncError::Conflict);
                }
                None
            }
            PushCondition::Any => self.existing_file().await?,
            PushCondition::IfMatch(expected) => {
                let Some(existing) = self.existing_file().await? else {
                    return Err(RemoteSyncError::Conflict);
                };
                if existing.version != *expected {
                    return Err(RemoteSyncError::Conflict);
                }
                Some(existing)
            }
        };
        let mut body = json!({
            "branch": self.config.branch,
            "content": STANDARD.encode(bytes),
            "commit_message": GIT_COMMIT_MESSAGE,
            "encoding": "base64",
        });
        let method = if let Some(existing) = existing {
            let last_commit_id = existing
                .last_commit_id
                .unwrap_or_else(|| existing.version.clone());
            body["last_commit_id"] = Value::String(last_commit_id);
            Method::PUT
        } else {
            Method::POST
        };
        let encoded_body = serde_json::to_vec(&body)
            .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
        let response = self
            .http
            .send(
                method,
                self.file_url(false)?,
                Some(&encoded_body),
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let etag = response
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let body = self.http.read_success_body(response).await?;
                let version = parse_gitlab_write_version(&body, etag.as_deref())?;
                Ok(PushOutcome {
                    etag: Some(version.clone()),
                    remote_id: Some(version),
                })
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED => {
                Err(RemoteSyncError::Conflict)
            }
            StatusCode::PAYLOAD_TOO_LARGE => Err(RemoteSyncError::PayloadTooLarge),
            _ => Err(self.http.response_error(response).await),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CnbConfig {
    pub endpoint: String,
    pub token: String,
    pub project: String,
    pub file_path: String,
    pub branch: String,
    pub allow_insecure_http: bool,
    pub timeout_secs: u64,
}

impl fmt::Debug for CnbConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CnbConfig")
            .field("endpoint", &self.endpoint)
            .field("token", &"[REDACTED]")
            .field("project", &self.project)
            .field("file_path", &self.file_path)
            .field("branch", &self.branch)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

impl CnbConfig {
    pub fn new(
        endpoint: impl Into<String>,
        token: impl Into<String>,
        project: impl Into<String>,
        file_path: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: token.into(),
            project: project.into(),
            file_path: file_path.into(),
            branch: DEFAULT_GIT_BRANCH.to_owned(),
            allow_insecure_http: false,
            timeout_secs: 30,
        }
    }

    pub fn with_branch(mut self, branch: impl Into<String>) -> Self {
        self.branch = branch.into();
        self
    }

    pub fn allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }
}

pub struct CnbClient {
    config: CnbConfig,
    http: GitHttp,
    git_endpoint: Url,
}

impl fmt::Debug for CnbClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CnbClient")
            .field("endpoint", &self.http.endpoint)
            .field("git_endpoint", &self.git_endpoint)
            .field("project", &self.config.project)
            .field("file_path", &self.config.file_path)
            .field("branch", &self.config.branch)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl CnbClient {
    pub fn new(config: CnbConfig) -> Result<Self, RemoteSyncError> {
        let endpoint = validate_remote_url(&config.endpoint, config.allow_insecure_http)?;
        validate_token(&config.token)?;
        validate_cnb_project(&config.project)?;
        validate_file_path(&config.file_path)?;
        validate_branch(&config.branch)?;
        validate_timeout(config.timeout_secs)?;
        let (api_endpoint, git_endpoint) = cnb_endpoints(&endpoint)?;
        let http = GitHttp::new(
            api_endpoint,
            &config.token,
            config.allow_insecure_http,
            config.timeout_secs,
            "",
            GitAuth::CnbApi,
        )?;
        Ok(Self {
            config,
            http,
            git_endpoint,
        })
    }

    fn project_path(&self) -> String {
        cnb_project_path(&self.config.project)
    }

    fn head_url(&self) -> Result<Url, RemoteSyncError> {
        self.http
            .url_with_query(&format!("{}/-/git/head", self.project_path()), &[])
    }

    fn branch_url(&self, branch: &str) -> Result<Url, RemoteSyncError> {
        self.http.url_with_query(
            &format!(
                "{}/-/git/branches/{}",
                self.project_path(),
                percent_encode(branch.as_bytes())
            ),
            &[],
        )
    }

    fn contents_url(&self, include_ref: bool) -> Result<Url, RemoteSyncError> {
        let path = percent_encode_path(&self.config.file_path);
        let mut query = Vec::new();
        if include_ref {
            query.push(("ref", self.config.branch.as_str()));
        }
        self.http.url_with_query(
            &format!("{}/-/git/contents/{path}", self.project_path()),
            &query,
        )
    }

    async fn default_branch(&self) -> Result<Option<String>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.head_url()?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_cnb_head(&body).map(Some)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn branch_commit(&self, branch: &str) -> Result<Option<String>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.branch_url(branch)?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_cnb_branch_commit(&body).map(Some)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn existing_file(&self) -> Result<Option<CnbRemoteFile>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_cnb_file(&body, false)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    fn git_url(&self) -> Result<Url, RemoteSyncError> {
        let mut url = self.git_endpoint.clone();
        let base_path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{base_path}/{}.git", self.config.project));
        Ok(url)
    }
}

#[async_trait]
impl SyncProvider for CnbClient {
    fn label(&self) -> &str {
        "CNB"
    }

    async fn test_connection(&self) -> Result<(), RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.head_url()?,
                None,
                RedirectPolicy::SameOriginOnly,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                parse_cnb_head(&body).map(|_| ())
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            StatusCode::NOT_FOUND => Err(RemoteSyncError::NotFound),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
        let response = self
            .http
            .send(
                Method::GET,
                self.contents_url(true)?,
                None,
                RedirectPolicy::PullMayChangeOrigin,
            )
            .await?;
        match response.status() {
            status if status.is_success() => {
                let body = self.http.read_success_body(response).await?;
                Ok(parse_cnb_file(&body, true)?.map(|file| RemoteSyncObject {
                    bytes: file.bytes.unwrap_or_default(),
                    etag: Some(file.version.clone()),
                    remote_id: Some(file.version),
                }))
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteSyncError::Unauthorized),
            _ => Err(self.http.response_error(response).await),
        }
    }

    async fn push(
        &self,
        bytes: &[u8],
        condition: PushCondition,
    ) -> Result<PushOutcome, RemoteSyncError> {
        if bytes.len() > MAX_SYNC_FILE_BYTES {
            return Err(RemoteSyncError::PayloadTooLarge);
        }
        let existing = match &condition {
            PushCondition::IfNoneMatchStar => {
                if self.existing_file().await?.is_some() {
                    return Err(RemoteSyncError::Conflict);
                }
                None
            }
            PushCondition::Any => self.existing_file().await?,
            PushCondition::IfMatch(expected) => {
                let Some(existing) = self.existing_file().await? else {
                    return Err(RemoteSyncError::Conflict);
                };
                if existing.version != *expected {
                    return Err(RemoteSyncError::Conflict);
                }
                Some(existing)
            }
        };
        let target_branch_exists = self.branch_commit(&self.config.branch).await?.is_some();
        if matches!(condition, PushCondition::IfMatch(_)) && !target_branch_exists {
            return Err(RemoteSyncError::Conflict);
        }
        if existing.is_some() && !target_branch_exists {
            return Err(RemoteSyncError::Conflict);
        }
        let base_branch = if target_branch_exists {
            Some(self.config.branch.clone())
        } else if let Some(head) = self.default_branch().await? {
            if self.branch_commit(&head).await?.is_some() {
                Some(head)
            } else {
                None
            }
        } else {
            None
        };
        let git_url = self.git_url()?;
        let token = self.config.token.trim().to_owned();
        let file_path = self.config.file_path.clone();
        let branch = self.config.branch.clone();
        let timeout_secs = self.config.timeout_secs;
        let payload = bytes.to_vec();
        let (blob_sha, commit_sha) = tokio::task::spawn_blocking(move || {
            cnb_push_with_git(
                &git_url,
                &token,
                &file_path,
                &branch,
                base_branch.as_deref(),
                &payload,
                timeout_secs,
            )
        })
        .await
        .map_err(|error| RemoteSyncError::Transport(format!("CNB Git task failed: {error}")))??;
        Ok(PushOutcome {
            etag: Some(blob_sha),
            remote_id: Some(commit_sha),
        })
    }
}

#[derive(Debug, Deserialize)]
struct GiteaFileResponse {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    sha: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    truncated: bool,
}

struct GiteaRemoteFile {
    bytes: Option<Vec<u8>>,
    version: String,
}

fn parse_gitea_file(
    body: &[u8],
    require_content: bool,
) -> Result<GiteaRemoteFile, RemoteSyncError> {
    let parsed: GiteaFileResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    if parsed.truncated {
        return Err(RemoteSyncError::TruncatedContent);
    }
    if parsed
        .size
        .is_some_and(|size| size > MAX_SYNC_FILE_BYTES as u64)
    {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    let version = validate_remote_version("Gitea SHA", &parsed.sha)?;
    let bytes = if require_content {
        Some(decode_remote_content(
            parsed.content.as_deref(),
            parsed.encoding.as_deref(),
            parsed.size,
            "Gitea",
        )?)
    } else {
        None
    };
    Ok(GiteaRemoteFile { bytes, version })
}

#[derive(Debug, Deserialize)]
struct GiteaWriteResponse {
    #[serde(default)]
    content: Option<GiteaWriteContent>,
    #[serde(default)]
    commit: Option<GiteaWriteCommit>,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GiteaWriteContent {
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GiteaWriteCommit {
    #[serde(default)]
    sha: Option<String>,
}

fn parse_gitea_write_version(body: &[u8], etag: Option<&str>) -> Result<String, RemoteSyncError> {
    let parsed: GiteaWriteResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let version = [
        parsed.content.and_then(|content| content.sha),
        parsed.sha,
        parsed.commit.and_then(|commit| commit.sha),
        etag.and_then(normalize_etag),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.trim().is_empty())
    .ok_or_else(|| {
        RemoteSyncError::InvalidPayload("Gitea write response did not include a version".to_owned())
    })?;
    validate_remote_version("Gitea new version", &version)
}

#[derive(Debug, Deserialize)]
struct GitLabFileResponse {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    last_commit_id: Option<String>,
    #[serde(default)]
    blob_id: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    truncated: bool,
}

struct GitLabRemoteFile {
    bytes: Option<Vec<u8>>,
    version: String,
    last_commit_id: Option<String>,
}

fn parse_gitlab_file(
    body: &[u8],
    require_content: bool,
) -> Result<GitLabRemoteFile, RemoteSyncError> {
    let parsed: GitLabFileResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    if parsed.truncated {
        return Err(RemoteSyncError::TruncatedContent);
    }
    if parsed
        .size
        .is_some_and(|size| size > MAX_SYNC_FILE_BYTES as u64)
    {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    let last_commit_id = parsed
        .last_commit_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(|value| validate_remote_version("GitLab last_commit_id", value))
        .transpose()?;
    let blob_id = parsed
        .blob_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(|value| validate_remote_version("GitLab blob_id", value))
        .transpose()?;
    let version = last_commit_id
        .clone()
        .or_else(|| blob_id.clone())
        .ok_or_else(|| {
            RemoteSyncError::InvalidPayload(
                "GitLab file response did not include last_commit_id or blob_id".to_owned(),
            )
        })?;
    let bytes = if require_content {
        Some(decode_remote_content(
            parsed.content.as_deref(),
            parsed.encoding.as_deref(),
            parsed.size,
            "GitLab",
        )?)
    } else {
        None
    };
    Ok(GitLabRemoteFile {
        bytes,
        version,
        last_commit_id,
    })
}

#[derive(Debug, Deserialize)]
struct GitLabWriteResponse {
    #[serde(default)]
    commit_id: Option<String>,
    #[serde(default)]
    blob_id: Option<String>,
}

fn parse_gitlab_write_version(body: &[u8], etag: Option<&str>) -> Result<String, RemoteSyncError> {
    let parsed: GitLabWriteResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let version = [
        parsed.commit_id,
        parsed.blob_id,
        etag.and_then(normalize_etag),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.trim().is_empty())
    .ok_or_else(|| {
        RemoteSyncError::InvalidPayload(
            "GitLab write response did not include a version".to_owned(),
        )
    })?;
    validate_remote_version("GitLab new version", &version)
}

#[derive(Debug, Deserialize)]
struct GiteeFileResponse {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default, rename = "type")]
    content_type: Option<String>,
    #[serde(default)]
    truncated: bool,
}

struct GiteeRemoteFile {
    bytes: Option<Vec<u8>>,
    version: String,
}

fn parse_gitee_file(
    body: &[u8],
    require_content: bool,
) -> Result<Option<GiteeRemoteFile>, RemoteSyncError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let object = match &value {
        Value::Array(items) if items.is_empty() => return Ok(None),
        Value::Array(items) => {
            return Err(RemoteSyncError::InvalidPayload(format!(
                "Gitee contents response returned {} entries instead of a file",
                items.len()
            )));
        }
        Value::Object(_) => value,
        _ => {
            return Err(RemoteSyncError::InvalidPayload(
                "Gitee contents response is not a file object".to_owned(),
            ));
        }
    };
    let parsed: GiteeFileResponse = serde_json::from_value(object)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    if parsed.truncated {
        return Err(RemoteSyncError::TruncatedContent);
    }
    if parsed.content_type.as_deref().is_some_and(|kind| {
        !kind.eq_ignore_ascii_case("file")
            && !kind.eq_ignore_ascii_case("blob")
            && !kind.eq_ignore_ascii_case("regular")
    }) {
        return Err(RemoteSyncError::InvalidPayload(
            "Gitee contents response is not a regular file".to_owned(),
        ));
    }
    if parsed
        .size
        .is_some_and(|size| size > MAX_SYNC_FILE_BYTES as u64)
    {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    let version = validate_remote_version(
        "Gitee SHA",
        parsed.sha.as_deref().ok_or_else(|| {
            RemoteSyncError::InvalidPayload("Gitee file response is missing sha".to_owned())
        })?,
    )?;
    let bytes = if require_content {
        Some(decode_remote_content(
            parsed.content.as_deref(),
            parsed.encoding.as_deref(),
            parsed.size,
            "Gitee",
        )?)
    } else {
        None
    };
    Ok(Some(GiteeRemoteFile { bytes, version }))
}

#[derive(Debug, Deserialize)]
struct GiteeWriteResponse {
    #[serde(default)]
    content: Option<GiteeWriteContent>,
    #[serde(default)]
    commit: Option<GiteeWriteCommit>,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GiteeWriteContent {
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GiteeWriteCommit {
    #[serde(default)]
    sha: Option<String>,
}

fn parse_gitee_write_version(body: &[u8], etag: Option<&str>) -> Result<String, RemoteSyncError> {
    let parsed: GiteeWriteResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let version = [
        parsed.content.and_then(|content| content.sha),
        parsed.sha,
        parsed.commit.and_then(|commit| commit.sha),
        etag.and_then(normalize_etag),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.trim().is_empty())
    .ok_or_else(|| {
        RemoteSyncError::InvalidPayload("Gitee write response did not include a version".to_owned())
    })?;
    validate_remote_version("Gitee new version", &version)
}

#[derive(Debug, Deserialize)]
struct CnbFileResponse {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default, rename = "type")]
    content_type: Option<String>,
}

struct CnbRemoteFile {
    bytes: Option<Vec<u8>>,
    version: String,
}

fn parse_cnb_file(
    body: &[u8],
    require_content: bool,
) -> Result<Option<CnbRemoteFile>, RemoteSyncError> {
    let parsed: CnbFileResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    if parsed
        .content_type
        .as_deref()
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("blob"))
    {
        return Err(RemoteSyncError::InvalidPayload(
            "CNB contents response is not a blob".to_owned(),
        ));
    }
    if parsed
        .size
        .is_some_and(|size| size > MAX_SYNC_FILE_BYTES as u64)
    {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    let version = validate_remote_version(
        "CNB SHA",
        parsed.sha.as_deref().ok_or_else(|| {
            RemoteSyncError::InvalidPayload("CNB file response is missing sha".to_owned())
        })?,
    )?;
    let bytes = if require_content {
        Some(decode_remote_content(
            parsed.content.as_deref(),
            parsed.encoding.as_deref(),
            parsed.size,
            "CNB",
        )?)
    } else {
        None
    };
    Ok(Some(CnbRemoteFile { bytes, version }))
}

#[derive(Debug, Deserialize)]
struct CnbHeadResponse {
    name: Option<String>,
}

fn parse_cnb_head(body: &[u8]) -> Result<String, RemoteSyncError> {
    let parsed: CnbHeadResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let name = parsed
        .name
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| {
            RemoteSyncError::InvalidPayload("CNB head response did not include a branch".to_owned())
        })?;
    validate_branch(&name)?;
    Ok(name)
}

#[derive(Debug, Deserialize)]
struct CnbBranchResponse {
    commit: Option<CnbBranchCommit>,
}

#[derive(Debug, Deserialize)]
struct CnbBranchCommit {
    #[serde(default)]
    sha: Option<String>,
}

fn parse_cnb_branch_commit(body: &[u8]) -> Result<String, RemoteSyncError> {
    let parsed: CnbBranchResponse = serde_json::from_slice(body)
        .map_err(|error| RemoteSyncError::InvalidPayload(error.to_string()))?;
    let sha = parsed
        .commit
        .and_then(|commit| commit.sha)
        .filter(|sha| !sha.trim().is_empty())
        .ok_or_else(|| {
            RemoteSyncError::InvalidPayload(
                "CNB branch response did not include a commit".to_owned(),
            )
        })?;
    validate_remote_version("CNB branch commit SHA", &sha)
}

fn decode_remote_content(
    content: Option<&str>,
    encoding: Option<&str>,
    declared_size: Option<u64>,
    provider: &str,
) -> Result<Vec<u8>, RemoteSyncError> {
    if let Some(encoding) = encoding
        && !encoding.trim().eq_ignore_ascii_case("base64")
    {
        return Err(RemoteSyncError::InvalidPayload(format!(
            "{provider} file content uses unsupported encoding '{encoding}'"
        )));
    }
    let content = content.ok_or_else(|| {
        RemoteSyncError::InvalidPayload(format!("{provider} file response is missing content"))
    })?;
    let max_encoded_bytes = MAX_SYNC_FILE_BYTES.div_ceil(3).saturating_mul(4);
    if content.len() > max_encoded_bytes {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    if !content.len().is_multiple_of(4)
        || !content
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(RemoteSyncError::InvalidPayload(format!(
            "{provider} file content is not strict base64"
        )));
    }
    let decoded = STANDARD.decode(content).map_err(|_| {
        RemoteSyncError::InvalidPayload(format!("{provider} file content is not valid base64"))
    })?;
    if STANDARD.encode(&decoded) != content {
        return Err(RemoteSyncError::InvalidPayload(format!(
            "{provider} file content is not canonical base64"
        )));
    }
    if declared_size.is_some_and(|size| size != decoded.len() as u64) {
        return Err(RemoteSyncError::TruncatedContent);
    }
    if decoded.len() > MAX_SYNC_FILE_BYTES {
        return Err(RemoteSyncError::PayloadTooLarge);
    }
    Ok(decoded)
}

fn validate_remote_version(label: &str, value: &str) -> Result<String, RemoteSyncError> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > MAX_GIT_VERSION_BYTES
        || value.chars().any(|character| {
            character.is_control() || character.is_whitespace() || character == '"'
        })
    {
        return Err(RemoteSyncError::InvalidPayload(format!(
            "{label} is invalid"
        )));
    }
    Ok(value.to_owned())
}

fn normalize_etag(etag: &str) -> Option<String> {
    let etag = etag.trim();
    let etag = etag.strip_prefix("W/").unwrap_or(etag).trim();
    let etag = etag
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(etag);
    if etag.is_empty() {
        None
    } else {
        Some(etag.to_owned())
    }
}

fn validate_token(token: &str) -> Result<(), RemoteSyncError> {
    let token = token.trim();
    if token.is_empty() || token.len() > MAX_GIT_TOKEN_BYTES || token.chars().any(char::is_control)
    {
        return Err(RemoteSyncError::InvalidConfig(
            "Git provider token is empty or invalid".to_owned(),
        ));
    }
    Ok(())
}

fn validate_timeout(timeout_secs: u64) -> Result<(), RemoteSyncError> {
    if !(1..=300).contains(&timeout_secs) {
        return Err(RemoteSyncError::InvalidConfig(
            "timeout must be between 1 and 300 seconds".to_owned(),
        ));
    }
    Ok(())
}

fn validate_identifier(label: &str, value: &str, max_bytes: usize) -> Result<(), RemoteSyncError> {
    let valid = !value.is_empty()
        && value.len() <= max_bytes
        && value != "."
        && value != ".."
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && !value.contains(['/', '\\']);
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(format!(
            "{label} is invalid"
        )));
    }
    Ok(())
}

fn validate_project(project: &str) -> Result<(), RemoteSyncError> {
    let valid = !project.is_empty()
        && project.len() <= MAX_GIT_PROJECT_BYTES
        && !project.starts_with('/')
        && !project.ends_with('/')
        && !project.contains("//")
        && !project.contains('\\')
        && !project
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && !project
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "GitLab project path or ID is invalid".to_owned(),
        ));
    }
    Ok(())
}

fn validate_cnb_project(project: &str) -> Result<(), RemoteSyncError> {
    let valid = !project.is_empty()
        && project.len() <= MAX_GIT_PROJECT_BYTES
        && !project.starts_with('/')
        && !project.ends_with('/')
        && !project.contains("//")
        && !project.contains('\\')
        && !project
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        && project.split('/').count() >= 2
        && !project
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "CNB repository must use the group/repository path format".to_owned(),
        ));
    }
    Ok(())
}

fn cnb_endpoints(endpoint: &Url) -> Result<(Url, Url), RemoteSyncError> {
    let host = endpoint
        .host_str()
        .ok_or_else(|| RemoteSyncError::InvalidConfig("URL has no host".to_owned()))?;
    let (api_host, git_host) = match host {
        "cnb.cool" | "www.cnb.cool" => ("api.cnb.cool".to_owned(), "cnb.cool".to_owned()),
        "api.cnb.cool" => ("api.cnb.cool".to_owned(), "cnb.cool".to_owned()),
        _ => (host.to_owned(), host.to_owned()),
    };
    let mut api = endpoint.clone();
    api.set_host(Some(&api_host))
        .map_err(|_| RemoteSyncError::InvalidConfig("invalid CNB API host".to_owned()))?;
    let mut git = endpoint.clone();
    git.set_host(Some(&git_host))
        .map_err(|_| RemoteSyncError::InvalidConfig("invalid CNB Git host".to_owned()))?;
    Ok((api, git))
}

fn cnb_project_path(project: &str) -> String {
    project
        .split('/')
        .map(|segment| percent_encode(segment.as_bytes()))
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_path(path: &str) -> String {
    path.split('/')
        .map(|segment| percent_encode(segment.as_bytes()))
        .collect::<Vec<_>>()
        .join("/")
}

fn validate_file_path(path: &str) -> Result<(), RemoteSyncError> {
    let valid = !path.is_empty()
        && path.len() <= MAX_GIT_CONFIG_VALUE_BYTES
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains("//")
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && !path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "sync file path must be a safe relative path".to_owned(),
        ));
    }
    Ok(())
}

struct TemporaryGitRepository {
    path: PathBuf,
}

impl TemporaryGitRepository {
    fn create() -> Result<Self, RemoteSyncError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        for _ in 0..16 {
            let counter = TEMPORARY_REPOSITORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "orbitdesk-cnb-{}-{}-{counter}",
                std::process::id(),
                now.as_nanos()
            ));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(RemoteSyncError::Transport(format!(
                        "failed to create temporary CNB worktree: {error}"
                    )));
                }
            }
        }
        Err(RemoteSyncError::Transport(
            "failed to allocate a unique temporary CNB worktree".to_owned(),
        ))
    }
}

impl Drop for TemporaryGitRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn cnb_push_with_git(
    git_url: &Url,
    token: &str,
    file_path: &str,
    branch: &str,
    base_branch: Option<&str>,
    payload: &[u8],
    timeout_secs: u64,
) -> Result<(String, String), RemoteSyncError> {
    let repository = TemporaryGitRepository::create()?;
    let hooks_path = repository
        .path
        .join(".orbitdesk-disabled-hooks")
        .to_string_lossy()
        .into_owned();
    let authorization = STANDARD.encode(format!("{CNB_GIT_USERNAME}:{token}"));
    let configs = vec![
        (
            "http.extraHeader".to_owned(),
            format!("Authorization: Basic {authorization}"),
        ),
        ("http.followRedirects".to_owned(), "false".to_owned()),
        ("http.lowSpeedLimit".to_owned(), "1".to_owned()),
        ("http.lowSpeedTime".to_owned(), timeout_secs.to_string()),
        ("commit.gpgsign".to_owned(), "false".to_owned()),
        ("core.autocrlf".to_owned(), "false".to_owned()),
        ("core.hooksPath".to_owned(), hooks_path),
        ("credential.helper".to_owned(), String::new()),
        ("user.name".to_owned(), "OrbitDesk".to_owned()),
        ("user.email".to_owned(), "orbitdesk@localhost".to_owned()),
    ];
    run_cnb_git(&repository.path, &configs, &["init", "--quiet"], token)?;
    run_cnb_git(
        &repository.path,
        &configs,
        &["remote", "add", "origin", git_url.as_str()],
        token,
    )?;
    if let Some(base_branch) = base_branch {
        let refspec = format!("refs/heads/{base_branch}:refs/orbitdesk/base");
        run_cnb_git(
            &repository.path,
            &configs,
            &["fetch", "--quiet", "--depth=1", "origin", refspec.as_str()],
            token,
        )?;
        run_cnb_git(
            &repository.path,
            &configs,
            &["checkout", "--quiet", "--detach", "refs/orbitdesk/base"],
            token,
        )?;
    } else {
        let head_ref = format!("refs/heads/{branch}");
        run_cnb_git(
            &repository.path,
            &configs,
            &["symbolic-ref", "HEAD", head_ref.as_str()],
            token,
        )?;
    }
    write_cnb_sync_file(&repository.path, file_path, payload)?;
    run_cnb_git(
        &repository.path,
        &configs,
        &["--literal-pathspecs", "add", "--", file_path],
        token,
    )?;
    run_cnb_git(
        &repository.path,
        &configs,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            GIT_COMMIT_MESSAGE,
        ],
        token,
    )?;
    let commit_output = run_cnb_git(
        &repository.path,
        &configs,
        &["rev-parse", "--verify", "HEAD"],
        token,
    )?;
    let commit_sha = parse_git_revision(&commit_output.stdout, "CNB commit")?;
    let blob_spec = format!("HEAD:{file_path}");
    let blob_output = run_cnb_git(
        &repository.path,
        &configs,
        &["rev-parse", "--verify", blob_spec.as_str()],
        token,
    )?;
    let blob_sha = parse_git_revision(&blob_output.stdout, "CNB blob")?;
    let push_ref = format!("HEAD:refs/heads/{branch}");
    run_cnb_git(
        &repository.path,
        &configs,
        &["push", "--porcelain", "origin", push_ref.as_str()],
        token,
    )?;
    Ok((blob_sha, commit_sha))
}

fn write_cnb_sync_file(
    repository: &Path,
    file_path: &str,
    payload: &[u8],
) -> Result<(), RemoteSyncError> {
    let segments = file_path.split('/').collect::<Vec<_>>();
    let Some((file_name, parent_segments)) = segments.split_last() else {
        return Err(RemoteSyncError::InvalidConfig(
            "sync file path is empty".to_owned(),
        ));
    };
    let mut current = repository.to_path_buf();
    for segment in parent_segments {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(RemoteSyncError::InvalidPayload(
                    "CNB repository path traverses a symbolic link".to_owned(),
                ));
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(RemoteSyncError::Conflict);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(RemoteSyncError::Transport(format!(
                    "failed to inspect CNB worktree path: {error}"
                )));
            }
        }
    }
    if !current.exists() {
        fs::create_dir_all(&current).map_err(|error| {
            RemoteSyncError::Transport(format!("failed to create CNB worktree directory: {error}"))
        })?;
    }
    let target = current.join(file_name);
    if let Ok(metadata) = fs::symlink_metadata(&target)
        && (metadata.file_type().is_symlink() || metadata.is_dir())
    {
        return Err(RemoteSyncError::Conflict);
    }
    fs::write(&target, payload).map_err(|error| {
        RemoteSyncError::Transport(format!("failed to write CNB sync file: {error}"))
    })
}

fn run_cnb_git(
    repository: &Path,
    configs: &[(String, String)],
    arguments: &[&str],
    token: &str,
) -> Result<Output, RemoteSyncError> {
    let mut command = Command::new("git");
    command
        .current_dir(repository)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "OrbitDesk")
        .env("GIT_AUTHOR_EMAIL", "orbitdesk@localhost")
        .env("GIT_COMMITTER_NAME", "OrbitDesk")
        .env("GIT_COMMITTER_EMAIL", "orbitdesk@localhost")
        .env("GIT_CONFIG_COUNT", configs.len().to_string())
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS");
    for (index, (key, value)) in configs.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            RemoteSyncError::Transport(
                "CNB writes require the system Git executable (git)".to_owned(),
            )
        } else {
            RemoteSyncError::Transport(format!("failed to launch Git for CNB: {error}"))
        }
    })?;
    if output.status.success() {
        return Ok(output);
    }
    Err(map_cnb_git_failure(&output, token))
}

fn parse_git_revision(output: &[u8], label: &str) -> Result<String, RemoteSyncError> {
    let value = std::str::from_utf8(output)
        .map_err(|_| RemoteSyncError::InvalidPayload(format!("{label} revision is not UTF-8")))?
        .trim();
    validate_remote_version(label, value)
}

fn map_cnb_git_failure(output: &Output, token: &str) -> RemoteSyncError {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    if lower.contains("non-fast-forward")
        || lower.contains("fetch first")
        || lower.contains("pre-receive hook declined")
        || lower.contains("protected branch")
        || lower.contains("stale info")
        || lower.contains("[rejected]")
        || lower.contains("failed to push some refs")
    {
        return RemoteSyncError::Conflict;
    }
    if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("access denied")
        || lower.contains("returned error: 401")
        || lower.contains("returned error: 403")
        || lower.contains("unauthorized")
    {
        return RemoteSyncError::Unauthorized;
    }
    if lower.contains("repository not found")
        || lower.contains("not found")
        || lower.contains("does not appear to be a git repository")
    {
        return RemoteSyncError::NotFound;
    }
    if lower.contains("too large") || lower.contains("returned error: 413") {
        return RemoteSyncError::PayloadTooLarge;
    }
    RemoteSyncError::Transport(format!(
        "CNB Git command failed: {}",
        redact_cnb_git_text(&combined, token)
    ))
}

fn redact_cnb_git_text(text: &str, token: &str) -> String {
    let token = token.trim();
    let basic = STANDARD.encode(format!("{CNB_GIT_USERNAME}:{token}"));
    let mut redacted = text
        .replace(&basic, "[REDACTED]")
        .replace(token, "[REDACTED]");
    let encoded = percent_encode(token.as_bytes());
    if encoded != token {
        redacted = redacted.replace(&encoded, "[REDACTED]");
    }
    redact_secrets(&redacted)
        .trim()
        .chars()
        .take(2_000)
        .collect()
}

fn validate_branch(branch: &str) -> Result<(), RemoteSyncError> {
    let valid = !branch.is_empty()
        && branch.len() <= 255
        && branch != "@"
        && !branch.starts_with('/')
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && !branch.contains("//")
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch.starts_with('.')
        && !branch.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
        && !branch.split('/').any(|segment| {
            segment.is_empty()
                || segment.starts_with('.')
                || segment.ends_with('.')
                || segment.ends_with(".lock")
        });
    if !valid {
        return Err(RemoteSyncError::InvalidConfig(
            "Git branch is not a valid ref name".to_owned(),
        ));
    }
    Ok(())
}

fn percent_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(bytes.len());
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(*byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[(byte >> 4) as usize]));
            encoded.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{cnb_endpoints, percent_encode, redact_cnb_git_text, resolve_redirect};
    use url::Url;

    #[test]
    fn git_redirects_reject_https_downgrade_and_embedded_credentials() {
        let secure = Url::parse("https://gitea.example.com/api/v1/repos/a/b").expect("url");
        assert!(resolve_redirect(&secure, "/api/v1/repos/c/d", true).is_ok());
        assert!(
            resolve_redirect(&secure, "http://gitea.example.com/api/v1/repos/a/b", true).is_err()
        );
        assert!(
            resolve_redirect(
                &secure,
                "https://user:secret@gitea.example.com/api/v1/repos/a/b",
                true,
            )
            .is_err()
        );
    }

    #[test]
    fn git_path_and_branch_components_use_canonical_percent_encoding() {
        assert_eq!(
            percent_encode("sync/状态 file.json".as_bytes()),
            "sync%2F%E7%8A%B6%E6%80%81%20file.json"
        );
        assert_eq!(
            percent_encode("feature/release+v1".as_bytes()),
            "feature%2Frelease%2Bv1"
        );
    }

    #[test]
    fn cnb_cloud_endpoint_derives_api_and_git_origins_without_touching_custom_hosts() {
        let cloud = Url::parse("https://cnb.cool").expect("url");
        let (api, git) = cnb_endpoints(&cloud).expect("cloud endpoints");
        assert_eq!(api.as_str(), "https://api.cnb.cool/");
        assert_eq!(git.as_str(), "https://cnb.cool/");

        let api_input = Url::parse("https://api.cnb.cool").expect("url");
        let (api, git) = cnb_endpoints(&api_input).expect("api endpoints");
        assert_eq!(api.as_str(), "https://api.cnb.cool/");
        assert_eq!(git.as_str(), "https://cnb.cool/");

        let custom = Url::parse("https://git.example.test:8443").expect("url");
        let (api, git) = cnb_endpoints(&custom).expect("custom endpoints");
        assert_eq!(api.as_str(), "https://git.example.test:8443/");
        assert_eq!(git.as_str(), "https://git.example.test:8443/");
    }

    #[test]
    fn cnb_git_errors_redact_plain_percent_encoded_and_basic_credentials() {
        let token = "cnb/secret+token";
        let basic = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            format!("cnb:{token}"),
        );
        let redacted = redact_cnb_git_text(&format!("{token} cnb%2Fsecret%2Btoken {basic}"), token);
        assert!(!redacted.contains(token));
        assert!(!redacted.contains("cnb%2Fsecret%2Btoken"));
        assert!(!redacted.contains(&basic));
        assert_eq!(redacted.matches("[REDACTED]").count(), 3);
    }
}
