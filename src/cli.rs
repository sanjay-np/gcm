use std::path::PathBuf;

use clap::{Parser, Subcommand};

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
    about = "Generate a git commit message with GitHub Copilot"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Only use staged changes.
    #[arg(short, long, conflicts_with = "all")]
    pub staged: bool,

    /// Use all changes: staged, unstaged, and untracked.
    #[arg(short, long)]
    pub all: bool,

    /// Commit staged changes with the generated message, without prompting.
    #[arg(short = 'c', long, alias = "auto-commit", conflicts_with_all = ["all", "print_prompt", "list_models"])]
    pub autocommit: bool,

    /// Path inside the git repository.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub repo: PathBuf,

    /// Copilot model to use.
    #[arg(short, long, value_name = "MODEL")]
    pub model: Option<String>,

    /// Sampling temperature (0.0-2.0).
    #[arg(short, long, value_name = "FLOAT")]
    pub temperature: Option<f64>,

    /// Maximum number of completion tokens.
    #[arg(long, value_name = "N")]
    pub max_tokens: Option<u32>,

    /// Extra instruction for the model (repeatable).
    #[arg(short = 'i', long = "instructions", value_name = "TEXT")]
    pub instructions: Vec<String>,

    /// Force Conventional Commits style.
    #[arg(long)]
    pub conventional: bool,

    /// Do not include current-file context in the prompt.
    #[arg(long)]
    pub no_context: bool,

    /// Print the prompt and exit without calling Copilot.
    #[arg(long, conflicts_with = "list_models")]
    pub print_prompt: bool,

    /// List available Copilot models and exit.
    #[arg(long)]
    pub list_models: bool,

    /// Verbose diagnostics to stderr.
    #[arg(short, long)]
    pub verbose: bool,
}
