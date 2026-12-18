mod cli;
mod config;
mod copilot;
mod git;
mod install;
mod message;
mod prompt;
mod worktree;

use std::io::{self, Write};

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
        let scale =
            |current: usize, floor| ((current as f64 * ratio) as usize).max(floor).min(current);
        Self {
            max_diff_chars: scale(self.max_diff_chars, 1_000),
            max_total_chars: scale(self.max_total_chars, 1_000),
            max_context_chars: scale(self.max_context_chars, 500),
        }
    }
}

fn print_output(text: &str) -> Result<()> {
    // A downstream command such as `head` can close the pipe early.
    match writeln!(io::stdout().lock(), "{text}") {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if let Some(command) = cli.command {
        return install::run(command);
    }

    if cli.list_models {
        let (oauth, source) = copilot::find_oauth_token()?;
        if cli.verbose {
            eprintln!("Using Copilot credentials from {source}");
        }
        let client = copilot::CopilotClient::authenticate(&oauth, cli.verbose)?;
        for model in client.list_models()? {
            print_output(&model)?;
        }
        return Ok(());
    }

    let message = run_in_repo(&cli, |repo, config, changes| {
        generate(&cli, repo, config, changes)
    })?;
    print_output(message.trim_end())
}

fn run_in_repo(
    cli: &Cli,
    generate: impl FnOnce(&Repo, &Config, CollectedChanges) -> Result<String>,
) -> Result<String> {
    let repo = git::discover(&cli.repo)?;
    let config = Config::load(&repo.root, cli)?;
    let pending = cli
        .autocommit
        .then(|| git::CommitState::capture(&repo.root))
        .transpose()?;
    let changes = git::collect_changes(
        &repo.root,
        ChangeOptions {
            staged_only: cli.staged || cli.autocommit,
            all: cli.all,
            no_untracked: cli.no_untracked,
            include_context: config.include_context,
            max_diff_chars: config.max_diff_chars,
            max_total_chars: config.max_total_chars,
        },
    )?;
    if changes.diff.trim().is_empty() {
        if cli.no_untracked {
            bail!(
                "no changes to tracked files. Stage new files with `git add <path>` or omit --no-untracked"
            );
        }
        bail!("no changes to describe. Check `git status` for details");
    }

    let message = generate(&repo, &config, changes)?;
    if message.trim().is_empty() {
        bail!("Copilot returned an empty commit message");
    }
    if config.conventional && !cli.print_prompt && !message::is_conventional(message.trim()) {
        bail!(
            "Copilot returned an invalid Conventional Commit. Expected `type: description` or `type(scope): description` and a blank line before any body. Retry or use --no-conventional"
        );
    }
    if let Some(state) = pending {
        state.commit(&repo.root, message.trim())?;
    }
    Ok(message)
}

fn generate(
    cli: &Cli,
    repo: &Repo,
    config: &Config,
    mut changes: CollectedChanges,
) -> Result<String> {
    let mut budget = Budget::from_config(config);
    let user_name = git::user_name(&repo.root);
    let repo_commits = git::recent_commits(&repo.root, None);
    let user_commits = user_name
        .as_deref()
        .map(|name| git::recent_commits(&repo.root, Some(name)))
        .unwrap_or_default();

    if cli.verbose {
        let scope = if changes.staged_only {
            "staged changes only"
        } else if cli.no_untracked {
            "working tree, tracked files only"
        } else {
            "working tree including untracked files"
        };
        eprintln!(
            "Repository: {} (branch {})\nInput: {scope}, {} file(s), {} diff chars, {} context file(s)",
            repo.name,
            repo.branch,
            changes.file_count,
            changes.diff.chars().count(),
            changes.context_files.len()
        );
    }

    if cli.print_prompt {
        if cli.verbose {
            report_settings(config, budget);
        }
        let prompt = build_prompt(repo, config, &repo_commits, &user_commits, &changes, budget);
        return Ok(prompt.debug());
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
        let tuned = Budget::for_model(limit, config);
        if tuned != budget {
            budget = tuned;
            changes.shrink_diff(budget.max_diff_chars, budget.max_total_chars);
        }
    }

    let mut prompt = build_prompt(repo, config, &repo_commits, &user_commits, &changes, budget);

    if cli.verbose {
        report_settings(config, budget);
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
                            changes.shrink_diff(budget.max_diff_chars, budget.max_total_chars);
                            prompt = build_prompt(
                                repo,
                                config,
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

    Ok(message::extract(response.content()?))
}

fn report_settings(config: &Config, budget: Budget) {
    eprintln!(
        "Model: {} (temperature {}, max tokens {})",
        config.model, config.temperature, config.max_tokens
    );
    eprintln!(
        "Prompt budget: {} diff chars total ({} per file), {} context chars",
        budget.max_total_chars,
        budget.max_diff_chars,
        if config.include_context {
            budget.max_context_chars
        } else {
            0
        }
    );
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

    use std::fs;
    use std::path::Path;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn staged_repo() -> (tempfile::TempDir, Cli) {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "commit.gpgSign", "false"]);
        fs::write(root.join("file"), "staged\n").unwrap();
        git(root, &["add", "file"]);
        let mut cli = Cli::parse_from(["gcm", "--autocommit"]);
        cli.repo = root.to_owned();
        (repo, cli)
    }

    #[test]
    fn autocommit_only_commits_the_index_with_a_literal_message() {
        let (repo, cli) = staged_repo();
        let root = repo.path();
        fs::write(root.join("file"), "unstaged\n").unwrap();
        fs::write(root.join("other"), "untracked\n").unwrap();
        let message = "feat: add file\n\nKeep $HOME and `example` literal.";
        run_in_repo(&cli, |_, _, changes| {
            assert!(changes.diff.contains("+staged"));
            assert!(!changes.diff.contains("unstaged"));
            assert!(!changes.diff.contains("untracked"));
            Ok(message.into())
        })
        .unwrap();
        assert_eq!(git(root, &["show", "HEAD:file"]), "staged\n");
        assert_eq!(git(root, &["log", "-1", "--format=%B"]).trim(), message);
        assert_eq!(git(root, &["status", "--porcelain"]), " M file\n?? other\n");
    }

    #[test]
    fn invalid_conventional_messages_are_neither_printed_nor_committed() {
        let (repo, mut cli) = staged_repo();
        cli.conventional = true;
        for commit in [false, true] {
            cli.autocommit = commit;
            let err = run_in_repo(&cli, |_, _, _| Ok("Add file".into())).unwrap_err();
            assert!(err.to_string().contains("Conventional Commit"));
        }
        assert_eq!(git(repo.path(), &["status", "--porcelain"]), "A  file\n");
        cli.conventional = false;
        cli.no_conventional = true;
        run_in_repo(&cli, |_, _, _| Ok("Add file".into())).unwrap();
        assert_eq!(
            git(repo.path(), &["log", "-1", "--format=%s"]),
            "Add file\n"
        );
    }

    #[test]
    fn autocommit_aborts_on_changed_index_or_branch() {
        let (repo, cli) = staged_repo();
        let root = repo.path();
        let result = run_in_repo(&cli, |_, _, _| {
            fs::write(root.join("file"), "different\n").unwrap();
            git(root, &["add", "file"]);
            Ok("test: stale".into())
        });
        assert!(result.unwrap_err().to_string().contains("rerun gcm"));
        let result = run_in_repo(&cli, |_, _, _| {
            git(root, &["symbolic-ref", "HEAD", "refs/heads/other"]);
            Ok("test: stale".into())
        });
        assert!(result.unwrap_err().to_string().contains("rerun gcm"));
        assert_eq!(git(root, &["status", "--porcelain"]), "A  file\n");
    }

    #[cfg(unix)]
    #[test]
    fn autocommit_respects_git_hook_failure() {
        use std::os::unix::fs::PermissionsExt;
        let (repo, cli) = staged_repo();
        let root = repo.path();
        let hooks = root.join(".git/test-hooks");
        fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("commit-msg");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        git(root, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let err = run_in_repo(&cli, |_, _, _| Ok("test: rejected".into())).unwrap_err();
        assert!(err.to_string().contains("git commit failed"));
        assert_eq!(git(root, &["status", "--porcelain"]), "A  file\n");
    }

    #[test]
    fn default_mode_and_failed_generation_leave_index_alone() {
        let (repo, mut cli) = staged_repo();
        assert!(run_in_repo(&cli, |_, _, _| Ok("  ".into())).is_err());
        assert!(run_in_repo(&cli, |_, _, _| bail!("offline")).is_err());
        cli.autocommit = false;
        run_in_repo(&cli, |_, _, _| Ok("test: preview".into())).unwrap();
        assert_eq!(git(repo.path(), &["status", "--porcelain"]), "A  file\n");
    }

    #[test]
    fn retry_never_increases_small_configured_limits() {
        let budget = Budget {
            max_diff_chars: 20,
            max_total_chars: 80,
            max_context_chars: 30,
        };
        assert_eq!(budget.scaled(0.5), budget);
    }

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
