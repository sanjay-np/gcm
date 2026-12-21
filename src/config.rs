use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::cli::Cli;
use crate::worktree;

const DEFAULT_MODEL: &str = "gpt-4o-mini";
const DEFAULT_TEMPERATURE: f64 = 0.1;
const DEFAULT_MAX_TOKENS: u32 = 400;
const DEFAULT_MAX_DIFF_CHARS: usize = 100_000;
const DEFAULT_MAX_TOTAL_CHARS: usize = 200_000;
const DEFAULT_MAX_CONTEXT_CHARS: usize = 100_000;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub model: String,
    #[serde(skip)]
    pub copilot_cli: bool,
    pub temperature: f64,
    pub max_tokens: u32,
    pub max_diff_chars: usize,
    pub max_total_chars: usize,
    pub max_context_chars: usize,
    pub include_context: bool,
    pub conventional: bool,
    pub instructions: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: DEFAULT_MODEL.to_string(),
            copilot_cli: false,
            temperature: DEFAULT_TEMPERATURE,
            max_tokens: DEFAULT_MAX_TOKENS,
            max_diff_chars: DEFAULT_MAX_DIFF_CHARS,
            max_total_chars: DEFAULT_MAX_TOTAL_CHARS,
            max_context_chars: DEFAULT_MAX_CONTEXT_CHARS,
            include_context: true,
            conventional: true,
            instructions: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FileConfig {
    model: Option<String>,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    max_diff_chars: Option<usize>,
    max_total_chars: Option<usize>,
    max_context_chars: Option<usize>,
    include_context: Option<bool>,
    conventional: Option<bool>,
    instructions: Option<Vec<String>>,
}

impl Config {
    pub fn load(repo_root: Option<&Path>, cli: &Cli) -> Result<Self> {
        let mut config = Config::default();
        if crate::auth::uses_copilot_cli() {
            config.copilot_cli = true;
            config.model = "auto".into();
        }

        if let Some(dir) = global_config_dir() {
            for name in ["gcm", "commit-message"] {
                let path = dir.join(name).join("config.json");
                match File::open(&path) {
                    Ok(file) => {
                        config.apply_file(read_config(file, &path)?);
                        break;
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => {
                        return Err(err)
                            .with_context(|| format!("failed to open {}", path.display()));
                    }
                }
            }
        }

        if let Some(repo_root) = repo_root {
            for name in [".gcm.json", ".commit-message.json"] {
                if let Some(file) = worktree::open_regular(repo_root, Path::new(name))
                    .with_context(|| format!("failed to open {name}"))?
                {
                    config.apply_file(read_config(file, &repo_root.join(name))?);
                    break;
                }
            }
        }
        config.apply_cli(cli);
        config.validate()?;
        Ok(config)
    }

    fn apply_file(&mut self, file: FileConfig) {
        if let Some(value) = file.model {
            self.model = value;
        }
        if let Some(value) = file.temperature {
            self.temperature = value;
        }
        if let Some(value) = file.max_tokens {
            self.max_tokens = value;
        }
        if let Some(value) = file.max_diff_chars {
            self.max_diff_chars = value;
        }
        if let Some(value) = file.max_total_chars {
            self.max_total_chars = value;
        }
        if let Some(value) = file.max_context_chars {
            self.max_context_chars = value;
        }
        if let Some(value) = file.include_context {
            self.include_context = value;
        }
        if let Some(value) = file.conventional {
            self.conventional = value;
        }
        if let Some(value) = file.instructions {
            self.instructions.extend(value);
        }
    }

    fn apply_cli(&mut self, cli: &Cli) {
        if let Some(value) = &cli.model {
            self.model = value.clone();
        }
        if let Some(value) = cli.temperature {
            self.temperature = value;
        }
        if let Some(value) = cli.max_tokens {
            self.max_tokens = value;
        }
        if cli.conventional || cli.kind.is_some() || cli.scope.is_some() {
            self.conventional = true;
        } else if cli.no_conventional {
            self.conventional = false;
        }
        if cli.no_context {
            self.include_context = false;
        }
        self.instructions.extend(cli.instructions.iter().cloned());
    }

    fn validate(&self) -> Result<()> {
        if self.model.trim().is_empty() {
            bail!("model must not be empty");
        }
        validate_temperature(self.temperature)?;
        if self.max_tokens == 0 {
            bail!("maxTokens must be greater than 0");
        }
        if self.max_diff_chars == 0 {
            bail!("maxDiffChars must be greater than 0");
        }
        if self.max_total_chars == 0 {
            bail!("maxTotalChars must be greater than 0");
        }
        if self.max_context_chars == 0 {
            bail!("maxContextChars must be greater than 0");
        }
        Ok(())
    }
}

pub fn validate_temperature(value: f64) -> Result<()> {
    if !(0.0..=2.0).contains(&value) {
        bail!("temperature must be between 0.0 and 2.0");
    }
    Ok(())
}

fn read_config(mut file: File, path: &Path) -> Result<FileConfig> {
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&contents)
        .with_context(|| format!("invalid config file: {}", path.display()))
}

pub fn global_config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_camel_case_fields() {
        let file: FileConfig = serde_json::from_str(
            r#"{"maxTokens":123,"includeContext":false,"instructions":["use imperative mood"]}"#,
        )
        .unwrap();
        assert_eq!(file.max_tokens, Some(123));
        assert_eq!(file.include_context, Some(false));
        assert_eq!(
            file.instructions,
            Some(vec!["use imperative mood".to_string()])
        );
    }

    #[test]
    fn later_files_override_scalars_and_append_instructions() {
        let mut config = Config::default();
        config.apply_file(FileConfig {
            model: Some("first-model".to_string()),
            instructions: Some(vec!["one".to_string()]),
            ..Default::default()
        });
        config.apply_file(FileConfig {
            model: Some("second-model".to_string()),
            instructions: Some(vec!["two".to_string()]),
            ..Default::default()
        });

        assert_eq!(config.model, "second-model");
        assert_eq!(config.instructions, vec!["one", "two"]);
    }

    #[test]
    fn rejects_invalid_temperature() {
        let config = Config {
            temperature: 3.0,
            ..Config::default()
        };
        assert!(config.validate().is_err());
    }
}
