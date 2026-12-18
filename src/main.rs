mod cli;
mod config;
mod copilot;
mod git;
mod message;
mod prompt;

use std::io::Write;

use anyhow::{Result, bail};
use clap::Parser;

use crate::cli::Cli;
use crate::config::Config;
use crate::git::{ChangeOptions, CollectedChanges, Repo};

fn main() {
    if let Err(err) = run() {
        let _ = writeln!(std::io::stderr(), "error: {err:#}");
        std::process::exit(1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Budget {
    max_diff_chars: usize,
    max_total_chars: usize,
    max_context_chars: usize,
}

impl Budget {
    fn from_config(config: &Config) -> Self {
        Self {
            max_diff_chars: config.max_diff_chars,
            max_total_chars: config.max_total_chars,
            max_context_chars: config.max_context_chars,
        }
    }

    fn for_model(limit_tokens: u64, config: &Config) -> Self {
        // Reserve room for the system prompt, repository details, recent commits,
        // instructions, and the reminder. The char-per-token ratio is deliberately
        // conservative for code-heavy diffs; if it is still too high, the chat call
        // retries with a smaller budget based on the API's token count.
        let overhead_tokens = 1_500.0;
        let usable_tokens = (limit_tokens as f64 * 0.85 - overhead_tokens).max(500.0);
        let usable_chars = usable_tokens * 2.8;
        let diff_budget = (usable_chars * 0.75) as usize;

        let max_total_chars = config.max_total_chars.min(diff_budget.max(1_000));
        let remaining_chars = (usable_chars - max_total_chars as f64).max(500.0) as usize;
        let max_context_chars = config.max_context_chars.min(remaining_chars);

        Self {
            max_diff_chars: config.max_diff_chars.min(diff_budget.max(1_000)),
            max_total_chars,
            max_context_chars,
        }
    }

    fn scaled(self, ratio: f64) -> Self {
        let ratio = ratio.clamp(0.1, 1.0);
        Self {
            max_diff_chars: ((self.max_diff_chars as f64 * ratio) as usize).max(1_000),
            max_total_chars: ((self.max_total_chars as f64 * ratio) as usize).max(1_000),
            max_context_chars: ((self.max_context_chars as f64 * ratio) as usize).max(500),
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if cli.list_models {
        let (oauth, source) = copilot::find_oauth_token()?;
        if cli.verbose {
            eprintln!("Using Copilot credentials from {source}");
        }
        let client = copilot::CopilotClient::authenticate(&oauth, cli.verbose)?;
        for model in client.list_models()? {
            println!("{model}");
        }
        return Ok(());
    }

    let repo = git::discover(&cli.repo)?;
    let config = Config::load(&repo.root, &cli)?;
    let mut budget = Budget::from_config(&config);

    let user_name = git::user_name(&repo.root);
    let repo_commits = git::recent_commits(&repo.root, None);
    let user_commits = user_name
        .as_deref()
        .map(|name| git::recent_commits(&repo.root, Some(name)))
        .unwrap_or_default();

    let mut changes = collect_changes(&repo.root, &cli, &config, budget)?;
    if changes.diff.trim().is_empty() {
        bail!("cannot generate a commit message because there are no changes");
    }

    if cli.print_prompt {
        let prompt = build_prompt(
            &repo,
            &config,
            &repo_commits,
            &user_commits,
            &changes,
            budget,
        );
        print!("{}", prompt.debug());
        return Ok(());
    }

    if cli.verbose {
        eprintln!(
            "Repository: {} (branch {}), {} file(s), {} diff chars, {} context file(s)",
            repo.name,
            repo.branch,
            changes.file_count,
            changes.diff.chars().count(),
            changes.context_files.len()
        );
    }

    let (oauth, source) = copilot::find_oauth_token()?;
    if cli.verbose {
        eprintln!("Using Copilot credentials from {source}");
    }
    let client = copilot::CopilotClient::authenticate(&oauth, cli.verbose)?;

    if let Some(limit) = client.model_prompt_limit(&config.model) {
        if cli.verbose {
            eprintln!("Model {} prompt token limit: {limit}", config.model);
        }
        let tuned = Budget::for_model(limit, &config);
        if tuned != budget {
            budget = tuned;
            changes = collect_changes(&repo.root, &cli, &config, budget)?;
        }
    }

    let mut prompt = build_prompt(
        &repo,
        &config,
        &repo_commits,
        &user_commits,
        &changes,
        budget,
    );

    if cli.verbose {
        eprintln!(
            "Model: {} (temperature {}, max tokens {})",
            config.model, config.temperature, config.max_tokens
        );
        eprintln!(
            "Prompt budget: {} diff chars total ({} per file), {} context chars",
            budget.max_total_chars, budget.max_diff_chars, budget.max_context_chars
        );
    }

    let mut attempts = 0u32;
    let response = loop {
        match client.chat(
            &config.model,
            &prompt.system,
            &prompt.user,
            config.temperature,
            config.max_tokens,
        ) {
            Ok(response) => break response,
            Err(err) => {
                if attempts < 2 {
                    let text = format!("{err:#}");
                    if let Some((actual, limit)) = copilot::parse_token_limit_error(&text) {
                        let ratio = (limit as f64 / actual.max(1) as f64) * 0.85;
                        let next = budget.scaled(ratio);
                        if next != budget {
                            if cli.verbose {
                                eprintln!(
                                    "Prompt exceeded the model limit ({actual} > {limit} tokens); retrying with {} diff chars and {} context chars",
                                    next.max_total_chars, next.max_context_chars
                                );
                            }
                            budget = next;
                            changes = collect_changes(&repo.root, &cli, &config, budget)?;
                            prompt = build_prompt(
                                &repo,
                                &config,
                                &repo_commits,
                                &user_commits,
                                &changes,
                                budget,
                            );
                            attempts += 1;
                            continue;
                        }
                    }
                }
                return Err(err);
            }
        }
    };

    let content = response
        .choices
        .first()
        .and_then(|choice| choice.message.content.as_deref())
        .unwrap_or_default();
    let message = message::extract(content);
    if message.trim().is_empty() {
        bail!("Copilot returned an empty commit message");
    }

    if cli.verbose {
        if let Some(usage) = &response.usage {
            eprintln!(
                "Tokens: {} prompt, {} completion",
                usage.prompt_tokens, usage.completion_tokens
            );
        }
        if let Some(model) = &response.model {
            eprintln!("Response model: {model}");
        }
    }

    println!("{}", message.trim());
    Ok(())
}

fn collect_changes(
    root: &std::path::Path,
    cli: &Cli,
    config: &Config,
    budget: Budget,
) -> Result<CollectedChanges> {
    git::collect_changes(
        root,
        ChangeOptions {
            staged_only: cli.staged,
            all: cli.all,
            include_context: config.include_context,
            max_diff_chars: budget.max_diff_chars,
            max_total_chars: budget.max_total_chars,
        },
    )
}

fn build_prompt(
    repo: &Repo,
    config: &Config,
    repo_commits: &[String],
    user_commits: &[String],
    changes: &CollectedChanges,
    budget: Budget,
) -> prompt::Prompt {
    prompt::build(&prompt::PromptOptions {
        repo_name: &repo.name,
        branch: &repo.branch,
        repo_commits,
        user_commits,
        diff: &changes.diff,
        context_files: &changes.context_files,
        instructions: &config.instructions,
        conventional: config.conventional,
        max_context_chars: budget.max_context_chars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_budget_respects_small_prompt_limit() {
        let config = Config::default();
        let budget = Budget::for_model(12_288, &config);

        assert!(budget.max_total_chars < config.max_total_chars);
        assert!(budget.max_context_chars < config.max_context_chars);
        assert!(budget.max_total_chars + budget.max_context_chars < 30_000);
    }

    #[test]
    fn model_budget_keeps_config_for_large_prompt_limit() {
        let config = Config::default();
        let budget = Budget::for_model(128_000, &config);

        assert_eq!(budget, Budget::from_config(&config));
    }

    #[test]
    fn scaling_shrinks_budget_with_floor() {
        let budget = Budget {
            max_diff_chars: 20_000,
            max_total_chars: 20_000,
            max_context_chars: 6_000,
        };
        let scaled = budget.scaled(0.5);
        assert_eq!(scaled.max_total_chars, 10_000);
        assert_eq!(scaled.max_context_chars, 3_000);

        let floor = budget.scaled(0.0001);
        assert_eq!(floor.max_total_chars, 2_000);
        assert_eq!(floor.max_context_chars, 600);
    }
}
