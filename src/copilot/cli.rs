// Use Copilot CLI's SDK transport. Copilot owns the credential and refreshes it.
mod install;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{ChatResponse, Choice, ModelInfo, ResponseMessage};

pub const INSTALL: &str = "Install GitHub Copilot CLI by running `gcm login` in a terminal or visit https://github.com/github/copilot-cli";
const SIGN_IN: &str = "No active Copilot CLI login. Run `gcm login`";
const TOKEN_VARS: [&str; 3] = ["COPILOT_GITHUB_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"];

fn command(dir: &TempDir) -> Command {
    let mut cmd = Command::new("copilot");
    cmd.current_dir(dir.path());
    // Make the user-local install available immediately and on later runs,
    // without editing shell profiles or overriding an existing PATH entry.
    #[cfg(unix)]
    if let Ok(target) = install::destination()
        && target.is_file()
        && let Some(bin) = target.parent()
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(std::env::split_paths(&path).chain([bin.to_owned()]))
        {
            cmd.env("PATH", path);
        }
    }
    for name in TOKEN_VARS {
        cmd.env_remove(name);
    }
    cmd
}

// Return false only when the executable is missing. A cancelled sign-in must
// never fall through to a different account or authentication method.
pub fn login(device_code: bool) -> Result<bool> {
    let dir = tempfile::tempdir()?;
    let mut cmd = command(&dir);
    cmd.arg("login");
    if device_code {
        cmd.arg("--device-code");
    }
    let status = match cmd.status() {
        Ok(status) => status,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if !install::offer()? {
                return Ok(false);
            }
            eprintln!("Starting Copilot CLI sign-in…");
            command(&dir).args(cmd.get_args()).status().context(
                "Copilot CLI was installed but could not start. Check PATH and retry `gcm login`",
            )?
        }
        Err(err) => return Err(err).context("could not start Copilot CLI"),
    };
    if !status.success() {
        bail!("Copilot CLI sign-in did not complete. Try `gcm login --device-code`");
    }
    Ok(true)
}

pub struct Client {
    rpc: Rpc,
    pub account: Option<String>,
    pub(super) models: Vec<ModelInfo>,
}

impl Client {
    pub fn connect() -> Result<Self> {
        let mut rpc = Rpc::start()?;
        let status = rpc.request("auth.getStatus", json!({}))?;
        if status["isAuthenticated"] != true || status["authType"] == "gh-cli" {
            bail!(SIGN_IN);
        }
        let account = status["login"].as_str().map(str::to_owned);
        let mut result = rpc.request("models.list", json!({}))?;
        let models: Vec<ModelInfo> = serde_json::from_value(result["models"].take())
            .context("unexpected Copilot CLI model list. Update Copilot CLI and retry")?;
        if models.is_empty() {
            bail!("Copilot CLI returned no models. Check your Copilot access");
        }
        Ok(Self {
            rpc,
            account,
            models,
        })
    }

    pub(super) fn chat(&mut self, model: &str, system: &str, user: &str) -> Result<ChatResponse> {
        if model != "auto" && !self.models.iter().any(|m| m.id == model) {
            bail!("Copilot CLI model unavailable. Run `gcm models` and select a listed model");
        }
        // Only send the reviewed prompt. The agent needs no tools, filesystem
        // access, repository instructions, hooks, or prior conversation.
        let session = self.rpc.request(
            "session.create",
            json!({
                "model": model, "clientName": "gcm",
                "systemMessage": {"mode": "replace", "content": system},
                "availableTools": [], "requestPermission": true,
                "enableConfigDiscovery": false, "enableFileHooks": false,
                "enableHostGitOperations": false, "enableSkills": false,
                "enableSessionStore": false, "enableSessionTelemetry": false,
                "enableOnDemandInstructionDiscovery": false,
                "infiniteSessions": {"enabled": false}, "memory": {"enabled": false},
                "streaming": false
            }),
        )?;
        let id = session["sessionId"]
            .as_str()
            .context("missing Copilot session ID")?;
        let reply = self
            .rpc
            .request("session.send", json!({"sessionId": id, "prompt": user}));
        let cleanup = self.rpc.request("session.delete", json!({"sessionId": id}));
        let content = reply?
            .as_str()
            .context("missing Copilot response")?
            .to_owned();
        if cleanup.is_err() {
            eprintln!("Warning: Copilot CLI could not remove the temporary session.");
        }
        Ok(ChatResponse {
            choices: vec![Choice {
                message: ResponseMessage {
                    content: Some(content),
                },
                finish_reason: None,
            }],
            model: Some(model.to_owned()),
            usage: None,
        })
    }
}

// One stdio child per command. A worker handles both writes and reads so even
// a stalled CLI that stops consuming a large diff can be terminated on timeout.
struct Rpc {
    child: Child,
    requests: mpsc::Sender<(&'static str, Value)>,
    replies: Receiver<Result<Value>>,
    _dir: TempDir,
}

impl Rpc {
    fn start() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut child = command(&dir)
            .args(["--headless", "--stdio", "--no-auto-update"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context(INSTALL)?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (requests, rx) = mpsc::channel::<(&'static str, Value)>();
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for (id, (method, params)) in rx.into_iter().enumerate() {
                let result = exchange(&mut input, &mut output, id, method, params);
                if tx.send(result).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            requests,
            replies,
            _dir: dir,
        })
    }

    fn request(&mut self, method: &'static str, params: Value) -> Result<Value> {
        self.requests
            .send((method, params))
            .map_err(|_| anyhow::anyhow!("Copilot CLI stopped"))?;
        let seconds = match method {
            "session.send" => 120,
            "session.delete" => 5,
            _ => 30,
        };
        self.replies
            .recv_timeout(Duration::from_secs(seconds))
            .with_context(|| format!("Copilot CLI did not respond to {method}"))?
            .with_context(|| format!("Copilot CLI failed during {method}"))
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn exchange(
    input: &mut impl Write,
    output: &mut impl BufRead,
    id: usize,
    method: &str,
    params: Value,
) -> Result<Value> {
    let packet =
        serde_json::to_vec(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
    write!(input, "Content-Length: {}\r\n\r\n", packet.len())?;
    input.write_all(&packet)?;
    input.flush()?;

    // The send acknowledgement and session events can arrive in either order.
    let mut acknowledged = false;
    let mut idle = false;
    let mut content = None;
    loop {
        let mut msg = read_message(output)?;
        if msg.get("method").is_some() && msg.get("id").is_some() {
            bail!("Copilot CLI requested an unsupported tool or interactive action");
        }
        if msg["id"] == id {
            if msg.get("error").is_some() {
                bail!(
                    "Copilot CLI rejected {method}. Check Copilot access and run `gcm login` again"
                );
            }
            if method != "session.send" {
                return Ok(msg["result"].take());
            }
            acknowledged = true;
        } else if method == "session.send"
            && msg["method"] == "session.event"
            && msg["params"]["sessionId"] == params["sessionId"]
        {
            let event = &mut msg["params"]["event"];
            match event["type"].as_str() {
                Some("assistant.message") => content = Some(event["data"]["content"].take()),
                Some("session.idle") => idle = true,
                Some("session.error") => bail!(
                    "Copilot CLI failed to generate a message. Check `gcm doctor` and the selected model"
                ),
                Some("permission.requested" | "tool.execution_start") => {
                    bail!("Copilot CLI requested a tool. Generation stopped")
                }
                _ => {}
            }
        }
        if acknowledged && idle {
            return content.context("Copilot CLI returned no message");
        }
    }
}

fn read_message(reader: &mut impl BufRead) -> Result<Value> {
    let mut size = None;
    let mut headers = reader.take(8192);
    loop {
        let mut line = String::new();
        if headers.read_line(&mut line)? == 0 {
            bail!("unexpected end of Copilot CLI output. Check `copilot --version`");
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            size = Some(value.trim().parse::<usize>()?);
        }
    }
    let size = size
        .filter(|n| *n <= 16 * 1024 * 1024)
        .context("invalid Copilot CLI message length")?;
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
