use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::validate_temperature;

// Release builds get their version from the workflow without a bot commit.
const VERSION: &str = match option_env!("GCM_RELEASE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install the latest release or rebuild the original Cargo checkout.
    Update {
        /// For Cargo installs, rebuild local files without pulling from Git.
        #[arg(long)]
        local: bool,
    },

    /// Remove this installation of gcm and keep configuration files.
    Uninstall,
}

#[derive(Debug, Parser)]
#[command(
    name = "gcm",
    version = VERSION,
    args_conflicts_with_subcommands = true,
    about = "Generate a Git commit message with GitHub Copilot and print it to stdout.\n\n\
             Uses staged changes when available. Otherwise, sends working tree changes\n\
             and untracked files. Only --autocommit creates a commit.",
    after_help = "Examples:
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

    /// Use the repository containing this directory or file.
    #[arg(
        short = 'C',
        long,
        value_name = "PATH",
        default_value = ".",
        help_heading = "Changes"
    )]
    pub repo: PathBuf,

    /// Commit staged changes without prompting.
    #[arg(short = 'c', long, alias = "auto-commit", conflicts_with_all = ["all", "print_prompt"])]
    pub autocommit: bool,

    /// Print the prompt offline, before model-specific limits.
    #[arg(short, long)]
    pub print_prompt: bool,

    /// List Copilot models. Can be combined with --verbose.
    #[arg(short, long, conflicts_with_all = [
        "staged", "all", "no_untracked", "repo", "autocommit", "print_prompt",
        "model", "temperature", "max_tokens", "instructions", "conventional", "no_conventional", "no_context"
    ])]
    pub list_models: bool,

    /// Print diagnostics to stderr.
    #[arg(short, long)]
    pub verbose: bool,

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

    /// Copilot model to use (default gpt-4o-mini).
    #[arg(short, long, value_name = "MODEL", value_parser = non_blank, help_heading = "Model")]
    pub model: Option<String>,

    /// Sampling temperature from 0 to 2 (default 0.1).
    #[arg(short, long, value_name = "FLOAT", allow_negative_numbers = true, value_parser = parse_temperature, help_heading = "Model")]
    pub temperature: Option<f64>,

    /// Maximum completion tokens, at least 1 (default 400).
    #[arg(long, value_name = "N", allow_negative_numbers = true, value_parser = clap::value_parser!(u32).range(1..), help_heading = "Model")]
    pub max_tokens: Option<u32>,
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
