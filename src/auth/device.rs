use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::Deserialize;

pub(super) fn client_id() -> Option<String> {
    std::env::var("GCM_GITHUB_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("GCM_GITHUB_CLIENT_ID").map(str::to_owned))
        .filter(|id| !id.trim().is_empty())
}

#[derive(Deserialize)]
struct Challenge {
    device_code: String,
    user_code: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct Reply {
    access_token: Option<String>,
    error: Option<String>,
    interval: Option<u64>,
}

impl Reply {
    fn finish(self, interval: &mut u64) -> Result<Option<String>> {
        match self.error.as_deref() {
            Some("authorization_pending") => Ok(None),
            Some("slow_down") => {
                *interval = interval.saturating_add(5).max(self.interval.unwrap_or(0));
                Ok(None)
            }
            Some("access_denied") => bail!("GitHub sign-in cancelled"),
            Some("expired_token") => bail!("GitHub code expired. Run `gcm login` again"),
            Some("device_flow_disabled" | "incorrect_client_credentials") => bail!(
                "Check the OAuth client ID and enable device flow, or use `gcm login --with-token`"
            ),
            Some(_) => bail!("GitHub declined device sign-in"),
            None => self
                .access_token
                .filter(|token| !token.is_empty())
                .map(Some)
                .context("GitHub did not provide a token"),
        }
    }
}

pub(super) fn authorize(id: &str) -> Result<String> {
    let client = Client::builder()
        .user_agent("gcm")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let challenge: Challenge = client
        .post("https://github.com/login/device/code")
        .header("Accept", "application/json")
        .json(&serde_json::json!({"client_id":id}))
        .send()?
        .error_for_status()?
        .json()
        .context(
            "could not start GitHub login. Check the client ID or run `gcm login --with-token`",
        )?;
    let start = Instant::now();
    let ttl = Duration::from_secs(challenge.expires_in);
    let mut interval = challenge.interval.max(1);
    eprintln!(
        "Open https://github.com/login/device and enter {}\nWaiting for GitHub approval…",
        challenge.user_code
    );
    loop {
        let wait = Duration::from_secs(interval);
        if start.elapsed().saturating_add(wait) >= ttl {
            bail!("GitHub code expired. Run `gcm login` again");
        }
        std::thread::sleep(wait);
        let reply: Reply = client
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .json(&serde_json::json!({
                "client_id":id,
                "device_code":challenge.device_code,
                "grant_type":"urn:ietf:params:oauth:grant-type:device_code"
            }))
            .send()?
            .error_for_status()?
            .json()?;
        if let Some(token) = reply.finish(&mut interval)? {
            return Ok(token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_flow_waits_backs_off_and_returns_the_approved_token() {
        let mut seconds = 5;
        for (error, interval, expected) in [
            ("authorization_pending", None, 5),
            ("slow_down", None, 10),
            ("slow_down", Some(20), 20),
        ] {
            let response = Reply {
                access_token: None,
                error: Some(error.into()),
                interval,
            };
            assert!(response.finish(&mut seconds).unwrap().is_none());
            assert_eq!(seconds, expected);
        }
        let approved: Reply = serde_json::from_str(r#"{"access_token":"example"}"#).unwrap();
        assert_eq!(approved.finish(&mut seconds).unwrap().unwrap(), "example");
    }

    #[test]
    fn device_flow_stops_on_denial_expiry_or_unexpected_responses() {
        for error in [
            "access_denied",
            "expired_token",
            "device_flow_disabled",
            "unknown",
        ] {
            let reply = Reply {
                access_token: Some("unused".into()),
                error: Some(error.into()),
                interval: None,
            };
            assert!(reply.finish(&mut 5).is_err());
        }
    }
}
