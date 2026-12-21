use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::validate_temperature;

// Release builds get their version from the workflow without a bot commit.
pub const VERSION: &str = match option_env!("GCM_RELEASE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Sign in through GitHub Copilot CLI in your browser.
    ///
    /// If Copilot CLI is missing, gcm asks before installing it in an interactive terminal.
    Login {
        /// Read a token from stdin or a hidden terminal prompt.
        #[arg(long)]
        with_token: bool,
        /// Use a one-time browser code, for example over SSH.
        #[arg(long, conflicts_with = "with_token")]
        device_code: bool,
    },
    /// Sign out of gcm locally and clear cached sessions.
    Logout,
    /// Check GitHub Copilot authentication.
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },

    /// Install the latest release or rebuild the original Cargo checkout.
    Update {
        /// Check for a newer GitHub release without installing it.
        #[arg(long, conflicts_with = "local")]
        check: bool,
        /// For Cargo installs, rebuild local files without pulling from Git.
        #[arg(long)]
        local: bool,
    },

    /// Remove this installation of gcm and keep configuration files.
    Uninstall,

    /// Create a project .gcm.json without overwriting settings.
    Init,
    /// Print the effective configuration as JSON.
    Config,
    /// Check Git, configuration, authentication and model access.
    Doctor,
    /// List available Copilot models.
    Models {
        /// Emit a JSON array of model IDs.
        #[arg(long)]
        json: bool,
        /// Print diagnostics to stderr.
        #[arg(short, long)]
        verbose: bool,
    },
    /// Print a shell completion script.
    Completions { shell: clap_complete::Shell },
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Check the active credential source and live Copilot access.
    Status,
}

#[derive(Debug, Parser)]
#[command(
    name = "gcm",
    version = VERSION,
    args_conflicts_with_subcommands = true,
    about = "Generate a Git commit subject and a bulleted summary with GitHub Copilot.\n\n\
             Uses staged changes when available. Otherwise, sends working tree changes\n\
             and untracked files. Use -c to commit or -I to review and commit.",
    after_help = "Examples:
  gcm --preview              Check selected files offline
  gcm -I                     Review, edit or regenerate before committing
  gcm -sp                    Preview the staged prompt offline
  gcm -a --no-untracked      Include all tracked changes
  gcm -c                     Commit staged changes without a prompt"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Use only staged changes. Fail if nothing is staged.
    #[arg(short, long, conflicts_with = "all", help_heading = "Changes")]
    pub staged: bool,

    /// Include staged, unstaged and untracked changes.
    #[arg(short, long, help_heading = "Changes")]
    pub all: bool,

    /// Exclude untracked files, including with --all.
    #[arg(long, help_heading = "Changes")]
    pub no_untracked: bool,

    /// Omit paths matching a Git ignore pattern (repeatable).
    #[arg(long, value_name = "PATTERN", value_parser = non_blank, help_heading = "Changes")]
    pub exclude: Vec<String>,

    /// Use the last commit. Only -c or -I rewrites its message.
    #[arg(long, conflicts_with_all = ["all","staged","no_untracked"], help_heading = "Changes")]
    pub amend: bool,

    /// Use the repository containing this directory or file.
    #[arg(
        short = 'C',
        long,
        value_name = "PATH",
        default_value = ".",
        help_heading = "Changes"
    )]
    pub repo: PathBuf,

    /// Commit staged changes or apply --amend without prompting.
    #[arg(short = 'c', long, alias = "auto-commit", conflicts_with_all = ["all", "print_prompt"])]
    pub autocommit: bool,

    /// Review staged changes, edit, regenerate or commit.
    #[arg(short = 'I',long, conflicts_with_all = ["autocommit","all","print_prompt","preview","edit","copy","count","json"])]
    pub interactive: bool,

    /// Edit the message in your Git editor before output or commit.
    #[arg(long, conflicts_with_all = ["print_prompt","preview","count"])]
    pub edit: bool,

    /// Copy the message to the clipboard.
    #[arg(long, conflicts_with_all = ["print_prompt","preview","count"])]
    pub copy: bool,

    /// List included and omitted files offline.
    #[arg(long, conflicts_with_all = ["autocommit","print_prompt","count","short","detailed","kind","scope","language","instructions","model","temperature","max_tokens","conventional","no_conventional"])]
    pub preview: bool,

    /// Emit JSON on stdout.
    #[arg(long)]
    pub json: bool,

    /// Generate 1 to 5 alternatives. Each uses a separate request.
    #[arg(short='n', long, value_parser=clap::value_parser!(u8).range(1..=5), conflicts_with_all=["autocommit","print_prompt"])]
    pub count: Option<u8>,

    /// Print the prompt offline, before model-specific limits.
    #[arg(short, long)]
    pub print_prompt: bool,

    /// List Copilot models. Accepts --verbose and --json.
    #[arg(short, long, conflicts_with_all = [
        "interactive","edit","copy","count","preview","amend","short","detailed","kind","scope","language","exclude",
        "staged", "all", "no_untracked", "repo", "autocommit", "print_prompt",
        "model", "temperature", "max_tokens", "instructions", "conventional", "no_conventional", "no_context"
    ])]
    pub list_models: bool,

    /// Print diagnostics to stderr.
    #[arg(short, long)]
    pub verbose: bool,

    /// Generate only a subject line.
    #[arg(long, conflicts_with = "detailed", help_heading = "Message")]
    pub short: bool,

    /// Explain the reasons and impact in the summary bullets.
    #[arg(long, help_heading = "Message")]
    pub detailed: bool,

    /// Require a Conventional Commit type.
    #[arg(long="type", value_name="TYPE",value_parser=commit_type,conflicts_with="no_conventional",help_heading="Message")]
    pub kind: Option<String>,

    /// Require a Conventional Commit scope.
    #[arg(long, value_parser=scope, conflicts_with="no_conventional",help_heading="Message")]
    pub scope: Option<String>,

    /// Request a language for the message.
    #[arg(long,value_name="LANG",value_parser=non_blank,help_heading="Message")]
    pub language: Option<String>,

    /// Extra instruction for the model (repeatable).
    #[arg(short = 'i', long = "instructions", value_name = "TEXT", value_parser = non_blank, help_heading = "Message")]
    pub instructions: Vec<String>,

    /// Enforce Conventional Commits (default).
    #[arg(long, help_heading = "Message")]
    pub conventional: bool,

    /// Allow messages in the repository's own style.
    #[arg(long, conflicts_with = "conventional", help_heading = "Message")]
    pub no_conventional: bool,

    /// Omit extra file context and keep the diff.
    #[arg(long, help_heading = "Message")]
    pub no_context: bool,

    /// Copilot model (default auto with Copilot CLI, otherwise gpt-4o-mini).
    #[arg(short, long, value_name = "MODEL", value_parser = non_blank, help_heading = "Model")]
    pub model: Option<String>,

    /// Direct API sampling temperature from 0 to 2 (default 0.1).
    #[arg(short, long, value_name = "FLOAT", allow_negative_numbers = true, value_parser = parse_temperature, help_heading = "Model")]
    pub temperature: Option<f64>,

    /// Direct API maximum completion tokens, at least 1 (default 400).
    #[arg(long, value_name = "N", allow_negative_numbers = true, value_parser = clap::value_parser!(u32).range(1..), help_heading = "Model")]
    pub max_tokens: Option<u32>,
}

impl Cli {
    pub fn bulleted_body(&self, conventional: bool) -> bool {
        !self.short && (conventional || self.detailed)
    }
}

fn commit_type(value: &str) -> Result<String, &'static str> {
    if !crate::message::valid_type(value) {
        return Err("expected a type such as fix or feat");
    }
    Ok(value.to_owned())
}

fn scope(value: &str) -> Result<String, &'static str> {
    let value = non_blank(value)?;
    if value.contains(['(', ')', ':']) || value.contains(char::is_control) {
        return Err("expected a scope such as auth or api");
    }
    Ok(value)
}

fn non_blank(value: &str) -> Result<String, &'static str> {
    if value.trim().is_empty() {
        return Err("value must not be blank");
    }
    Ok(value.trim().to_owned())
}

fn parse_temperature(value: &str) -> anyhow::Result<f64> {
    let temperature = value.parse()?;
    validate_temperature(temperature)?;
    Ok(temperature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn model_listing_accepts_verbose_but_rejects_generation_options() {
        let cli = Cli::try_parse_from(["gcm", "-lv"]).unwrap();
        assert!(cli.list_models && cli.verbose);
        for options in [
            &["--staged"][..],
            &["--all"],
            &["--no-untracked"],
            &["--repo", "."],
            &["--auto-commit"],
            &["--print-prompt"],
            &["--model", "demo"],
            &["--temperature", "1"],
            &["--max-tokens", "100"],
            &["-i", "test"],
            &["--conventional"],
            &["--no-conventional"],
            &["--no-context"],
        ] {
            let args = ["gcm", "--list-models"]
                .into_iter()
                .chain(options.iter().copied());
            let err = Cli::try_parse_from(args).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{options:?}");
        }
    }
}
