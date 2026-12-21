mod auth;
mod cache;
mod cli;
mod commands;
mod config;
mod copilot;
mod git;
mod install;
mod message;
mod privacy;
mod prompt;
mod terminal;
mod worktree;

use std::io::{self, IsTerminal, Write};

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
    let cli = Cli::try_parse().unwrap_or_else(|err| {
        // Clap normally repeats unexpected arguments, which could be a token.
        if err.use_stderr() && std::env::args_os().nth(1).as_deref() == Some("login".as_ref()) {
            clap::Error::raw(
                err.kind(),
                "Use `gcm login [--device-code | --with-token]`. Supply tokens through stdin or the hidden prompt.\n",
            )
            .exit();
        }
        err.exit();
    });
    if let Some(command) = &cli.command {
        return commands::run(&cli, command);
    }
    if cli.list_models {
        return commands::models(cli.verbose, cli.json);
    }
    if cli.interactive && !io::stdin().is_terminal() {
        bail!("--interactive requires a terminal");
    }

    let mut session = Session::default();
    let output = run_in_repo(&cli, |repo, config, changes| {
        session.generate(&cli, repo, config, changes)
    })?;
    if !output.is_empty() {
        print_output(output.trim_end())?;
    }
    Ok(())
}

fn run_in_repo(
    cli: &Cli,
    generate: impl FnMut(&Repo, &Config, &CollectedChanges) -> Result<String>,
) -> Result<String> {
    run_with_input(cli, generate, io::stdin().lock())
}

fn run_with_input(
    cli: &Cli,
    mut generate: impl FnMut(&Repo, &Config, &CollectedChanges) -> Result<String>,
    mut input: impl io::BufRead,
) -> Result<String> {
    let repo = git::discover(&cli.repo)?;
    let mut config = Config::load(Some(&repo.root), cli)?;
    let committing = cli.autocommit || cli.interactive;
    let pending = committing
        .then(|| git::CommitState::capture(&repo.root))
        .transpose()?;
    let changes = git::collect_changes(
        &repo.root,
        ChangeOptions {
            staged_only: cli.staged || committing,
            all: cli.all,
            amend: cli.amend,
            exclude: &cli.exclude,
            no_untracked: cli.no_untracked,
            include_context: config.include_context,
            max_diff_chars: config.max_diff_chars,
            max_total_chars: config.max_total_chars,
            max_context_chars: config.max_context_chars,
        },
    )?;
    let scope = if cli.amend {
        "last commit"
    } else if changes.staged_only {
        "staged changes only"
    } else if cli.no_untracked {
        "working tree, tracked files only"
    } else {
        "working tree including untracked files"
    };
    if cli.verbose {
        eprintln!(
            "Repository: {} (branch {})\nInput: {scope}, {} file(s), {} diff chars, {} context file(s)",
            repo.name,
            repo.branch,
            changes.paths.len(),
            changes.diff.chars().count(),
            changes.context_files.len()
        );
    }
    if cli.preview {
        if cli.json {
            return Ok(serde_json::json!({"source":scope,"files":changes.paths, "omitted":changes.omitted}).to_string());
        }
        let mut output = format!("Input: {scope}\nIncluded files ({})", changes.paths.len());
        for path in &changes.paths {
            output.push_str(&format!("\n  {}", path.escape_debug()));
        }
        if !changes.omitted.is_empty() {
            output.push_str("\nOmitted from prompt");
            for path in &changes.omitted {
                output.push_str(&format!("\n  {}", path.escape_debug()));
            }
        }
        return Ok(output);
    }
    if !changes.omitted.is_empty() {
        eprintln!(
            "warning: {} file(s) excluded from the prompt. Use --preview to inspect omissions.",
            changes.omitted.len()
        );
        if committing && !cli.amend {
            eprintln!("Git will still commit ALL staged files.");
        }
    }
    if changes.diff.trim().is_empty() {
        if !changes.omitted.is_empty() {
            bail!("no changes left after filtering. Check --preview and .gcmignore");
        }
        if cli.no_untracked {
            bail!(
                "no changes to tracked files. Stage new files with `git add <path>` or omit --no-untracked"
            );
        }
        bail!("no changes to describe. Check `git status` for details");
    }

    prompt::customize(cli, &repo, &changes, &mut config);
    if cli.print_prompt {
        let text = generate(&repo, &config, &changes)?;
        return Ok(if cli.json {
            serde_json::json!({"prompt":text}).to_string()
        } else {
            text
        });
    }

    let mut messages = Vec::<String>::new();
    let mut last = None;
    while messages.len() < usize::from(cli.count.unwrap_or(1)) {
        let mut message = suggestion(cli, &config, &messages, last.as_deref(), |request| {
            generate(&repo, request, &changes)
        })?;
        last = message.lines().next().map(str::to_owned);
        if cli.interactive {
            match terminal::review(
                cli,
                &repo.root,
                &mut message,
                config.conventional,
                &mut input,
            )? {
                terminal::Review::Cancel => return Ok(String::new()),
                terminal::Review::Regenerate => {
                    if let Some(state) = &pending {
                        state.verify(&repo.root)?;
                    }
                    terminal::status("Reusing unchanged input");
                    continue;
                }
                terminal::Review::Commit => {}
            }
        } else if cli.edit {
            message = terminal::edit(&repo.root, &message)?;
            message::validate(&message, cli, config.conventional)?;
        }
        if cli.copy {
            terminal::copy(&message)?;
        }
        messages.push(message);
    }
    if let Some(state) = pending {
        state.commit(&repo.root, &messages[0], cli.amend)?;
    }
    if cli.json {
        return Ok(serde_json::json!({"messages":messages,"committed":committing,"amended":committing && cli.amend}).to_string());
    }
    Ok(messages.join("\n\n---\n\n"))
}

fn suggestion(
    cli: &Cli,
    config: &Config,
    messages: &[String],
    last: Option<&str>,
    mut generate: impl FnMut(&Config) -> Result<String>,
) -> Result<String> {
    let mut request = config.clone();
    if let Some(previous) = last {
        request.instructions.push(format!(
            "Use different wording from this previous subject: {previous}"
        ));
    }
    let mut retry = false;
    loop {
        let raw = generate(&request)?;
        let text = raw.trim().to_owned();
        let result = message::validate_generated(&text, cli, config.conventional).and_then(|_| {
            if messages.contains(&text) || last == text.lines().next() {
                bail!("generate a distinct alternative");
            }
            Ok(())
        });
        match result {
            Ok(()) => return Ok(text),
            Err(err) if !retry => {
                retry = true;
                if cli.verbose {
                    eprintln!("Retrying after invalid message: {err}");
                }
                request.instructions.push(format!(
                    "Correction required: {err}. Return only the corrected message."
                ));
            }
            Err(err) => {
                bail!("Copilot returned an invalid message after retrying. {err}");
            }
        }
    }
}

#[derive(Default)]
struct Session {
    client: Option<copilot::CopilotClient>,
    history: Option<(Vec<String>, Vec<String>)>,
    budget: Option<Budget>,
}

impl Session {
    fn generate(
        &mut self,
        cli: &Cli,
        repo: &Repo,
        config: &Config,
        original: &CollectedChanges,
    ) -> Result<String> {
        let mut budget = self.budget.unwrap_or_else(|| Budget::from_config(config));
        let mut changes = original.clone();
        let (repo_commits, user_commits) = self.history.get_or_insert_with(|| {
            std::thread::scope(|s| {
                let recent = s.spawn(|| git::recent_commits(&repo.root, None, cli.amend));
                let user = git::user_name(&repo.root)
                    .map(|name| git::recent_commits(&repo.root, Some(&name), cli.amend))
                    .unwrap_or_default();
                (recent.join().expect("Git log worker"), user)
            })
        });
        let mut prompt = build_prompt(repo, config, repo_commits, user_commits, &changes, budget);
        privacy::check_prompt(&prompt.user)?;
        if cli.print_prompt {
            if cli.verbose {
                report_settings(config, budget);
            }
            return Ok(prompt.debug());
        }

        terminal::status("Generating commit message…");
        if self.client.as_ref().is_none_or(|client| client.expired()) {
            let client = copilot::connect(cli.verbose)?;
            if matches!(client, copilot::CopilotClient::Cli(_))
                && (cli.temperature.is_some() || cli.max_tokens.is_some())
            {
                eprintln!(
                    "Copilot CLI manages sampling and output limits. It ignores --temperature and --max-tokens."
                );
            }
            let model = &config.model;
            if let Some(limit) = client.model_prompt_limit(model) {
                if cli.verbose {
                    eprintln!("Model {model} prompt token limit: {limit}");
                }
                budget = Budget::for_model(limit, config);
            }
            self.client = Some(client);
        }
        let client = self.client.as_mut().unwrap();
        if budget != Budget::from_config(config) {
            changes.shrink_diff(budget.max_diff_chars, budget.max_total_chars);
            prompt = build_prompt(repo, config, repo_commits, user_commits, &changes, budget);
        }
        if cli.verbose {
            report_settings(config, budget);
        }

        let mut attempts = 0u32;
        let response = loop {
            if budget != Budget::from_config(config) {
                privacy::check_prompt(&prompt.user)?;
            }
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
                                    repo_commits,
                                    user_commits,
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

        self.budget = Some(budget);
        Ok(message::extract(response.content()?))
    }
}

fn report_settings(config: &Config, budget: Budget) {
    if config.copilot_cli {
        eprintln!("Model: {} (Copilot CLI)", config.model);
    } else {
        eprintln!(
            "Model: {} (temperature {}, max tokens {})",
            config.model, config.temperature, config.max_tokens
        );
    }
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
        let message =
            "feat: add file\n\n- Added the staged file.\n- Kept $HOME and `example` literal.";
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
            Ok("test: stale\n\n- Added a file.".into())
        });
        assert!(result.unwrap_err().to_string().contains("rerun gcm"));
        let result = run_in_repo(&cli, |_, _, _| {
            git(root, &["symbolic-ref", "HEAD", "refs/heads/other"]);
            Ok("test: stale\n\n- Added a file.".into())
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
        let err = run_in_repo(&cli, |_, _, _| {
            Ok("test: rejected\n\n- Added a file.".into())
        })
        .unwrap_err();
        assert!(err.to_string().contains("git commit failed"));
        assert_eq!(git(root, &["status", "--porcelain"]), "A  file\n");
    }

    #[test]
    fn default_mode_and_failed_generation_leave_index_alone() {
        let (repo, mut cli) = staged_repo();
        assert!(run_in_repo(&cli, |_, _, _| Ok("  ".into())).is_err());
        assert!(run_in_repo(&cli, |_, _, _| bail!("offline")).is_err());
        cli.autocommit = false;
        run_in_repo(
            &cli,
            |_, _, _| Ok("test: preview\n\n- Added a file.".into()),
        )
        .unwrap();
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
    #[test]
    fn amend_uses_head_only_and_preserves_pending_work() {
        let (repo, mut cli) = staged_repo();
        let root = repo.path();
        git(root, &["commit", "-qm", "original"]);
        let tree = git(root, &["rev-parse", "HEAD^{tree}"]);
        fs::write(root.join("file"), "pending\n").unwrap();
        git(root, &["add", "file"]);
        fs::write(root.join("file"), "later\n").unwrap();
        let status = git(root, &["status", "--porcelain"]);
        cli.amend = true;
        cli.autocommit = false;
        run_in_repo(&cli, |_, _, changes| {
            assert!(changes.diff.contains("+staged"));
            assert!(!changes.diff.contains("pending") && !changes.diff.contains("later"));
            Ok("feat: preview\n\n- Added a file.".into())
        })
        .unwrap();
        assert_eq!(git(root, &["log", "-1", "--format=%s"]), "original\n");
        cli.autocommit = true;
        run_in_repo(
            &cli,
            |_, _, _| Ok("feat: amended\n\n- Added a file.".into()),
        )
        .unwrap();
        assert_eq!(git(root, &["log", "-1", "--format=%s"]), "feat: amended\n");
        assert_eq!(git(root, &["rev-parse", "HEAD^{tree}"]), tree);
        assert_eq!(git(root, &["show", ":file"]), "pending\n");
        assert_eq!(git(root, &["status", "--porcelain"]), status);
    }

    #[test]
    fn interactive_cancel_eof_and_regenerate_are_safe() {
        let (repo, mut cli) = staged_repo();
        cli.autocommit = false;
        cli.interactive = true;
        for input in ["q\n", ""] {
            let output = run_with_input(
                &cli,
                |_, _, _| Ok("test: cancel\n\n- Added a file.".into()),
                input.as_bytes(),
            )
            .unwrap();
            assert!(output.is_empty());
            assert_eq!(git(repo.path(), &["status", "--porcelain"]), "A  file\n");
        }
        let mut attempts = 0;
        let msg = run_with_input(
            &cli,
            |_, _, changes| {
                attempts += 1;
                assert!(changes.diff.contains("+staged"));
                Ok(format!("feat: attempt {attempts}\n\n- Added a file."))
            },
            "r\n\n".as_bytes(),
        )
        .unwrap();
        assert_eq!(msg, "feat: attempt 2\n\n- Added a file.");
        assert_eq!(
            git(repo.path(), &["log", "-1", "--format=%s"]),
            "feat: attempt 2\n"
        );
    }

    #[test]
    fn retries_bad_format_and_reports_multiple_suggestions_as_json() {
        let (repo, _) = staged_repo();
        let mut cli = Cli::parse_from([
            "gcm", "--count", "2", "--type", "fix", "--scope", "cli", "--short", "--json",
        ]);
        cli.repo = repo.path().to_owned();
        let mut attempts = 0;
        let out = run_in_repo(&cli, |_, config, _| {
            attempts += 1;
            match attempts {
                1 => Ok("feat: wrong type".into()),
                2 => {
                    assert!(
                        config
                            .instructions
                            .last()
                            .unwrap()
                            .contains("expected commit type fix")
                    );
                    Ok("fix(cli): first".into())
                }
                3 => Ok("fix(cli): first".into()),
                4 => Ok("fix(cli): second".into()),
                _ => panic!("unexpected retry"),
            }
        })
        .unwrap();
        let data: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            data["messages"],
            serde_json::json!(["fix(cli): first", "fix(cli): second"])
        );
        assert_eq!(data["committed"], false);
        assert_eq!(attempts, 4);
    }

    #[test]
    fn default_generation_corrects_a_missing_summary_before_committing() {
        let (repo, mut cli) = staged_repo();
        cli.conventional = true;
        let expected = "feat: enhance commit message generation and privacy features\n\n- Introduced a privacy filter for sensitive files.\n- Added tests for excluded files.";
        let mut calls = 0;
        let output = run_in_repo(&cli, |_, config, _| {
            calls += 1;
            if calls == 1 {
                return Ok("feat: enhance commit message generation and privacy features".into());
            }
            assert!(
                config
                    .instructions
                    .last()
                    .unwrap()
                    .contains("starting with `- `")
            );
            Ok(expected.into())
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(output, expected);
        assert_eq!(
            git(repo.path(), &["log", "-1", "--format=%B"]).trim(),
            expected
        );
    }

    #[test]
    fn retries_only_once_and_does_not_commit_invalid_output() {
        let (repo, mut cli) = staged_repo();
        cli.detailed = true;
        let mut calls = 0;
        let result = run_in_repo(&cli, |_, _, _| {
            calls += 1;
            Ok("feat: missing body".into())
        });
        assert!(result.is_err());
        assert_eq!(calls, 2);
        assert_eq!(git(repo.path(), &["status", "--porcelain"]), "A  file\n");
    }

    #[cfg(unix)]
    #[test]
    fn editor_uses_the_git_setting_and_validates_edits() {
        if std::env::var_os("GIT_EDITOR").is_some() {
            return;
        }
        let (repo, mut cli) = staged_repo();
        let root = repo.path();
        cli.edit = true;
        cli.conventional = true;
        git(
            root,
            &[
                "config",
                "core.editor",
                r#"sh -c 'echo invalid > "$1"' editor"#,
            ],
        );
        let result = run_in_repo(
            &cli,
            |_, _, _| Ok("feat: initial\n\n- Added a file.".into()),
        );
        assert!(result.is_err());
        assert_eq!(git(root, &["status", "--porcelain"]), "A  file\n");
        git(
            root,
            &[
                "config",
                "core.editor",
                r#"sh -c 'echo "feat: edited" > "$1"' editor"#,
            ],
        );
        run_in_repo(
            &cli,
            |_, _, _| Ok("feat: initial\n\n- Added a file.".into()),
        )
        .unwrap();
        assert_eq!(git(root, &["log", "-1", "--format=%s"]), "feat: edited\n");
    }
}
