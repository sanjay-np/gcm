use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "commit-message",
    version,
    about = "Generate a git commit message with GitHub Copilot"
)]
pub struct Cli {
    /// Only use staged changes.
    #[arg(short, long, conflicts_with = "all")]
    pub staged: bool,

    /// Use all changes: staged, unstaged, and untracked.
    #[arg(short, long)]
    pub all: bool,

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
    #[arg(long)]
    pub print_prompt: bool,

    /// List available Copilot models and exit.
    #[arg(long)]
    pub list_models: bool,

    /// Verbose diagnostics to stderr.
    #[arg(short, long)]
    pub verbose: bool,
}
