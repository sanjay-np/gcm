pub mod cli;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::cache::Cache;
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const USER_AGENT_VALUE: &str = "GitHubCopilotChat/0.26.7";
const EDITOR_VERSION: &str = "vscode/1.99.3";
const EDITOR_PLUGIN_VERSION: &str = "copilot-chat/0.26.7";
const INTEGRATION_ID: &str = "vscode-chat";
const TOKEN_URL: &str = "https://api.github.com/copilot_internal/v2/token";
const DEFAULT_API_BASE: &str = "https://api.githubcopilot.com";

pub enum CopilotClient {
    Direct(DirectClient),
    Cli(cli::Client),
}

pub struct DirectClient {
    cache: Option<Cache>,
    http: Client,
    api_base: String,
    token: String,
    expires_at: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct TokenResponse {
    expires_at: Option<u64>,
    token: String,
    #[serde(default)]
    endpoints: Option<Endpoints>,
}

impl TokenResponse {
    fn direct(token: &str) -> Self {
        Self {
            token: token.to_owned(),
            // Only short-lived, exchanged tokens may go in the session cache.
            expires_at: None,
            endpoints: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Endpoints {
    #[serde(default)]
    api: Option<String>,
}

#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    max_tokens: u32,
    stream: bool,
}

#[derive(Debug, Deserialize)]
pub struct ChatResponse {
    pub model: Option<String>,
    choices: Vec<Choice>,
    #[serde(default)]
    pub usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: ResponseMessage,
    finish_reason: Option<String>,
}

impl ChatResponse {
    pub fn content(&self) -> Result<&str> {
        let choice = self
            .choices
            .first()
            .context("Copilot returned no choices")?;
        match choice.finish_reason.as_deref() {
            Some("length") => {
                bail!("Copilot cut the message short. Increase --max-tokens and try again")
            }
            Some("content_filter") => {
                bail!("Copilot filtered the response. Review the input with --print-prompt")
            }
            _ => Ok(choice.message.content.as_deref().unwrap_or_default()),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ResponseMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
}

#[derive(Serialize, Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelInfo>,
}

#[derive(Serialize, Deserialize)]
struct ModelInfo {
    id: String,
    #[serde(default)]
    capabilities: Option<ModelCapabilities>,
}

#[derive(Serialize, Deserialize)]
struct ModelCapabilities {
    #[serde(default)]
    limits: Option<ModelLimits>,
}

#[derive(Serialize, Deserialize)]
struct ModelLimits {
    #[serde(default)]
    max_prompt_tokens: Option<u64>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn connect(verbose: bool) -> Result<CopilotClient> {
    connection(verbose, true)
}

pub fn connection(verbose: bool, cached: bool) -> Result<CopilotClient> {
    match crate::auth::credentials()? {
        crate::auth::Credential::CopilotCli => {
            if verbose {
                eprintln!("Using the GitHub Copilot CLI session");
            }
            Ok(CopilotClient::Cli(cli::Client::connect()?))
        }
        crate::auth::Credential::Token(oauth, source) => {
            if verbose {
                eprintln!("Using Copilot credentials from {source}");
            }
            DirectClient::authenticate(&oauth, verbose, cached)
                .map(CopilotClient::Direct)
                .with_context(|| format!("Copilot authentication failed using {source}"))
        }
    }
}

impl CopilotClient {
    pub fn expired(&self) -> bool {
        matches!(self, Self::Direct(c) if c.expires_at.is_some_and(|t| t <= now() + 30))
    }

    pub fn list_models(&self) -> Result<Vec<String>> {
        let mut ids: Vec<String> = match self {
            Self::Direct(c) => c.fetch_models()?.data.into_iter().map(|m| m.id).collect(),
            Self::Cli(c) => c.models.iter().map(|m| m.id.clone()).collect(),
        };
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    pub fn model_prompt_limit(&self, model: &str) -> Option<u64> {
        match self {
            Self::Direct(c) => c.model_prompt_limit(model),
            Self::Cli(c) => c
                .models
                .iter()
                .find(|m| m.id == model)
                .and_then(|m| m.capabilities.as_ref()?.limits.as_ref()?.max_prompt_tokens),
        }
    }

    pub fn chat(
        &mut self,
        model: &str,
        system: &str,
        user: &str,
        temperature: f64,
        max_tokens: u32,
    ) -> Result<ChatResponse> {
        match self {
            Self::Direct(c) => c.chat(model, system, user, temperature, max_tokens),
            Self::Cli(c) => c.chat(model, system, user),
        }
    }
}

impl DirectClient {
    fn authenticate(oauth_token: &str, verbose: bool, cached: bool) -> Result<Self> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()
            .context("failed to build HTTP client")?;

        let cache = cached.then(|| Cache::new(oauth_token)).flatten();
        let token: TokenResponse = if oauth_token.starts_with("github_pat_") {
            TokenResponse::direct(oauth_token)
        } else if let Some(hit) = cache.as_ref().and_then(|c| c.read("session", now() + 30)) {
            if verbose {
                eprintln!("Reusing cached Copilot session");
            }
            hit
        } else {
            let token = Self::exchange(&http, oauth_token)?;
            if let (Some(cache), Some(expiry)) = (&cache, token.expires_at) {
                cache.write("session", expiry, &token);
            }
            token
        };
        let api_base = token
            .endpoints
            .and_then(|endpoints| endpoints.api)
            .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
        let api_base = api_base.trim_end_matches('/').to_string();

        if verbose {
            eprintln!("Copilot API: {api_base}");
        }

        Ok(Self {
            cache,
            http,
            api_base,
            token: token.token,
            expires_at: token.expires_at,
        })
    }

    fn exchange(http: &Client, oauth_token: &str) -> Result<TokenResponse> {
        let response = http
            .get(TOKEN_URL)
            .headers(token_headers(oauth_token)?)
            .send()
            .context("failed to contact the GitHub Copilot token service")?;

        let status = response.status();
        // The editor token exchange may be unavailable to a GitHub OAuth app.
        // Copilot still checks the user token on the actual API request.
        if status == reqwest::StatusCode::NOT_FOUND
            && (oauth_token.starts_with("gho_") || oauth_token.starts_with("ghu_"))
        {
            return Ok(TokenResponse::direct(oauth_token));
        }
        if !status.is_success() {
            if status == reqwest::StatusCode::UNAUTHORIZED {
                bail!(
                    "GitHub rejected the credentials (HTTP 401). Check token environment variables or run `gcm login`."
                );
            }
            bail!(
                "failed to obtain a Copilot token (HTTP {status}). Check Copilot access or run `gcm login`."
            );
        }

        response
            .json()
            .context("the Copilot token service returned an unexpected response")
    }

    fn check_auth(&self, status: reqwest::StatusCode) -> Result<()> {
        if status == reqwest::StatusCode::UNAUTHORIZED {
            if let Some(cache) = &self.cache {
                cache.invalidate();
            }
            bail!(
                "Copilot rejected the session (HTTP 401). Check the active token or run `gcm login` to replace a saved login"
            );
        }
        Ok(())
    }

    // Verify access without using the session cache or sending repository data.
    pub fn verify(oauth: &str) -> Result<Option<String>> {
        let client = Self::authenticate(oauth, false, false)?;
        if client.fetch_models()?.data.is_empty() {
            bail!("Copilot returned no available models for this account");
        }

        // Some tokens grant Copilot access without profile access.
        let account = client
            .http
            .get("https://api.github.com/user")
            .headers(token_headers(oauth)?)
            .timeout(Duration::from_secs(10))
            .send()
            .ok()
            .and_then(|response| response.error_for_status().ok())
            .and_then(|response| response.json::<Value>().ok())
            .and_then(|value| value["login"].as_str().map(str::to_owned));
        Ok(account)
    }

    pub fn model_prompt_limit(&self, model: &str) -> Option<u64> {
        let models = self
            .cache
            .as_ref()
            .and_then(|c| c.read("models", now()))
            .or_else(|| self.fetch_models().ok())?;
        models
            .data
            .into_iter()
            .find(|entry| entry.id == model)
            .and_then(|entry| entry.capabilities)
            .and_then(|capabilities| capabilities.limits)
            .and_then(|limits| limits.max_prompt_tokens)
    }

    fn fetch_models(&self) -> Result<ModelsResponse> {
        let response = self
            .http
            .get(format!("{}/models", self.api_base))
            .headers(self.auth_headers()?)
            .send()
            .context("failed to contact the Copilot models endpoint")?;

        let status = response.status();
        self.check_auth(status)?;
        if !status.is_success() {
            bail!(
                "failed to list Copilot models (HTTP {status}). Check the account's plan and Copilot permissions"
            );
        }

        let models: ModelsResponse = response
            .json()
            .context("the Copilot models endpoint returned an unexpected response")?;
        if let Some(cache) = &self.cache {
            cache.write("models", now() + 600, &models);
        }
        Ok(models)
    }

    pub fn chat(
        &self,
        model: &str,
        system: &str,
        user: &str,
        temperature: f64,
        max_tokens: u32,
    ) -> Result<ChatResponse> {
        let mut payload = ChatRequest {
            model,
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: system,
                },
                ChatMessage {
                    role: "user",
                    content: user,
                },
            ],
            temperature: Some(temperature),
            max_tokens,
            stream: false,
        };

        let (mut status, mut body) = self.send_chat(&payload)?;

        // Some models (for example reasoning models) reject the temperature field.
        if status == reqwest::StatusCode::BAD_REQUEST && temperature_unsupported(&body) {
            payload.temperature = None;
            (status, body) = self.send_chat(&payload)?;
        }

        if !status.is_success() {
            let detail = body_preview(&body);
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                bail!("Copilot rate limit exceeded (HTTP 429). Try again later.{detail}");
            }
            bail!("Copilot chat request failed (HTTP {status}).{detail}");
        }

        serde_json::from_str(&body)
            .context("the Copilot chat endpoint returned an unexpected response")
    }

    fn send_chat(&self, payload: &ChatRequest<'_>) -> Result<(reqwest::StatusCode, String)> {
        let response = self
            .http
            .post(format!("{}/chat/completions", self.api_base))
            .headers(self.auth_headers()?)
            .json(payload)
            .send()
            .context("failed to contact the Copilot chat endpoint")?;

        let status = response.status();
        self.check_auth(status)?;
        let body = response.text().unwrap_or_default();
        Ok((status, body))
    }

    fn auth_headers(&self) -> Result<HeaderMap> {
        let mut headers = base_headers();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", self.token))
                .context("invalid Copilot token")?,
        );
        Ok(headers)
    }
}

pub fn external_credentials() -> Result<Option<(String, String)>> {
    if let Some(token) = gh_auth_token() {
        return Ok(Some((token, "GitHub CLI (gh)".to_string())));
    }

    for path in copilot_config_paths() {
        if let Some(token) = read_oauth_from_file(&path)? {
            return Ok(Some((token, path.display().to_string())));
        }
    }

    Ok(None)
}

fn gh_auth_token() -> Option<String> {
    let output = Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if token.is_empty() { None } else { Some(token) }
}

fn copilot_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let dir = PathBuf::from(xdg).join("github-copilot");
        paths.push(dir.join("apps.json"));
        paths.push(dir.join("hosts.json"));
    }
    if let Some(home) = dirs::home_dir() {
        let dir = home.join(".config").join("github-copilot");
        paths.push(dir.join("apps.json"));
        paths.push(dir.join("hosts.json"));
    }
    if cfg!(windows) {
        for base in [dirs::config_dir(), dirs::data_local_dir()]
            .into_iter()
            .flatten()
        {
            let dir = base.join("github-copilot");
            paths.push(dir.join("apps.json"));
            paths.push(dir.join("hosts.json"));
        }
    }

    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

fn read_oauth_from_file(path: &Path) -> Result<Option<String>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("failed to read {}", path.display())),
    };

    let value: Value = match serde_json::from_str(&contents) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let Some(object) = value.as_object() else {
        return Ok(None);
    };

    let mut fallback = None;
    for (key, entry) in object {
        let Some(token) = entry.get("oauth_token").and_then(Value::as_str) else {
            continue;
        };
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if key.contains("github.com") {
            return Ok(Some(token.to_string()));
        }
        if fallback.is_none() {
            fallback = Some(token.to_string());
        }
    }

    Ok(fallback)
}

fn base_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
    headers.insert("editor-version", HeaderValue::from_static(EDITOR_VERSION));
    headers.insert(
        "editor-plugin-version",
        HeaderValue::from_static(EDITOR_PLUGIN_VERSION),
    );
    headers.insert(
        "copilot-integration-id",
        HeaderValue::from_static(INTEGRATION_ID),
    );
    headers
}

fn token_headers(oauth_token: &str) -> Result<HeaderMap> {
    let mut headers = base_headers();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("token {oauth_token}")).context("invalid GitHub token")?,
    );
    Ok(headers)
}

fn body_preview(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let preview: String = trimmed.chars().take(500).collect();
    format!(" Response: {preview}")
}

/// Parses the Copilot API error for prompts that exceed the model limit.
/// Returns `(actual_tokens, limit_tokens)`.
pub fn parse_token_limit_error(message: &str) -> Option<(u64, u64)> {
    if !message.contains("model_max_prompt_tokens_exceeded")
        && !message.contains("exceeds the limit of")
    {
        return None;
    }
    let actual = number_after(message, "prompt token count of ")?;
    let limit = number_after(message, "exceeds the limit of ")?;
    Some((actual, limit))
}

fn number_after(text: &str, prefix: &str) -> Option<u64> {
    let index = text.find(prefix)?;
    let rest = &text[index + prefix.len()..];
    let digits: String = rest
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn temperature_unsupported(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("temperature")
        && (lower.contains("unsupported")
            || lower.contains("not supported")
            || lower.contains("does not support")
            || lower.contains("unrecognized"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fine_grained_tokens_are_used_directly_without_an_editor_session() {
        let client = DirectClient::authenticate("github_pat_test", false, false).unwrap();
        assert_eq!(client.api_base, DEFAULT_API_BASE);
        assert_eq!(
            client.auth_headers().unwrap()[AUTHORIZATION],
            "Bearer github_pat_test"
        );
        assert!(client.expires_at.is_none());
    }

    #[test]
    fn rejects_incomplete_messages_before_they_can_be_committed() {
        for (reason, hint) in [
            ("length", "--max-tokens"),
            ("content_filter", "--print-prompt"),
        ] {
            let response: ChatResponse = serde_json::from_value(serde_json::json!({
                "choices": [{"finish_reason": reason, "message": {"content": "partial"}}]
            }))
            .unwrap();
            assert!(response.content().unwrap_err().to_string().contains(hint));
        }
    }

    #[test]
    fn accepts_complete_messages_with_or_without_a_finish_reason() {
        for reason in [Some("stop"), None] {
            let response: ChatResponse = serde_json::from_value(serde_json::json!({
                "choices": [{"finish_reason": reason, "message": {"content": "done"}}]
            }))
            .unwrap();
            assert_eq!(response.content().unwrap(), "done");
        }
    }

    #[test]
    fn reads_oauth_token_from_apps_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apps.json");
        fs::write(
            &path,
            r#"{"github.com:app":{"user":"someone","oauth_token":"token-value"}}"#,
        )
        .unwrap();
        assert_eq!(
            read_oauth_from_file(&path).unwrap().as_deref(),
            Some("token-value")
        );
    }

    #[test]
    fn prefers_github_com_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apps.json");
        fs::write(
            &path,
            r#"{"other":{"oauth_token":"other-token"},"github.com:app":{"oauth_token":"github-token"}}"#,
        )
        .unwrap();
        assert_eq!(
            read_oauth_from_file(&path).unwrap().as_deref(),
            Some("github-token")
        );
    }

    #[test]
    fn missing_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            read_oauth_from_file(&dir.path().join("missing.json"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn previews_error_body() {
        assert_eq!(body_preview("  boom  "), " Response: boom");
        assert_eq!(body_preview(""), "");
    }

    #[test]
    fn parses_token_limit_error() {
        let message = r#"Copilot chat request failed (HTTP 400). Response: {"error":{"message":"prompt token count of 37061 exceeds the limit of 12288","code":"model_max_prompt_tokens_exceeded"}}"#;
        assert_eq!(parse_token_limit_error(message), Some((37061, 12288)));
        assert_eq!(parse_token_limit_error("some other error"), None);
    }

    #[test]
    fn detects_unsupported_temperature() {
        assert!(temperature_unsupported(
            r#"{"error":{"message":"Unsupported value: 'temperature' does not support 0.1"}}"#
        ));
        assert!(!temperature_unsupported(
            r#"{"error":{"message":"prompt token count exceeded"}}"#
        ));
    }
}
