use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test User"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    dir
}

fn write(dir: &Path, path: &str, contents: &str) {
    let full = dir.join(path);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, contents).unwrap();
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gcm"))
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join(".git/test-config"))
        .args(args)
        .output()
        .expect("run gcm")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_works() {
    let output = Command::new(env!("CARGO_BIN_EXE_gcm"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).contains("gcm"));
}

#[test]
fn reports_no_changes() {
    let repo = init_repo();
    write(repo.path(), "README.md", "hello\n");
    commit_all(repo.path(), "docs: add readme");

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no changes"));
}

#[test]
fn staged_change_is_included() {
    let repo = init_repo();
    write(
        repo.path(),
        "greet.js",
        "export function greet(name) {\n  return `Hello, ${name}!`;\n}\n",
    );
    commit_all(repo.path(), "feat: add greeting helper");
    write(
        repo.path(),
        "greet.js",
        "export function greet(name) {\n  return `Hi, ${name}!`;\n}\n",
    );
    git(repo.path(), &["add", "greet.js"]);

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let out = stdout(&output);
    assert!(out.contains("Repository name:"));
    assert!(out.contains("Branch name: main"));
    assert!(out.contains("feat: add greeting helper"));
    assert!(out.contains("<user-commits>"));
    assert!(out.contains("CODE CHANGES"));
    assert!(out.contains("-  return `Hello, ${name}!`;"));
    assert!(out.contains("+  return `Hi, ${name}!`;"));
    assert!(out.contains("# ORIGINAL CODE:"));
    assert!(out.contains("// greet.js"));
}

#[test]
fn auto_mode_ignores_unstaged_when_staged_exists() {
    let repo = init_repo();
    write(repo.path(), "a.txt", "one\n");
    commit_all(repo.path(), "chore: add a");
    write(repo.path(), "a.txt", "staged\n");
    git(repo.path(), &["add", "a.txt"]);
    write(repo.path(), "a.txt", "unstaged\n");

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let out = stdout(&output);
    assert!(out.contains("+staged"));
    assert!(!out.contains("+unstaged"));
}

#[test]
fn all_flag_includes_unstaged_changes() {
    let repo = init_repo();
    write(repo.path(), "a.txt", "one\n");
    commit_all(repo.path(), "chore: add a");
    write(repo.path(), "a.txt", "staged\n");
    git(repo.path(), &["add", "a.txt"]);
    write(repo.path(), "a.txt", "unstaged\n");

    let output = run(repo.path(), &["--print-prompt", "--all"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let out = stdout(&output);
    assert!(out.contains("-one"));
    assert!(out.contains("+unstaged"));
    assert!(!out.contains("+staged"));
}

#[test]
fn untracked_file_is_included_when_nothing_is_staged() {
    let repo = init_repo();
    write(repo.path(), "README.md", "hi\n");
    commit_all(repo.path(), "docs: add readme");
    write(repo.path(), "new.txt", "brand new\n");

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let out = stdout(&output);
    assert!(out.contains("diff --git a/new.txt b/new.txt"));
    assert!(out.contains("+brand new"));
}

#[test]
fn works_without_any_commits() {
    let repo = init_repo();
    write(repo.path(), "first.txt", "first line\n");
    git(repo.path(), &["add", "first.txt"]);

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("+first line"));
}

#[test]
fn staged_flag_errors_without_staged_changes() {
    let repo = init_repo();
    write(repo.path(), "README.md", "hi\n");
    commit_all(repo.path(), "docs: add readme");
    write(repo.path(), "README.md", "hi there\n");

    let output = run(repo.path(), &["--print-prompt", "--staged"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no staged changes"));
}

#[test]
fn project_config_instructions_are_used() {
    let repo = init_repo();
    write(
        repo.path(),
        ".gcm.json",
        r#"{"instructions":["Use imperative mood"],"conventional":true}"#,
    );
    write(repo.path(), "a.txt", "one\n");
    commit_all(repo.path(), "chore: add a");
    write(repo.path(), "a.txt", "two\n");
    git(repo.path(), &["add", "a.txt"]);

    let output = run(repo.path(), &["--print-prompt"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let out = stdout(&output);
    assert!(out.contains("Use imperative mood"));
    assert!(out.contains("Conventional Commits"));
}

#[test]
fn no_context_flag_omits_original_code() {
    let repo = init_repo();
    write(repo.path(), "a.txt", "one\n");
    commit_all(repo.path(), "chore: add a");
    write(repo.path(), "a.txt", "two\n");
    git(repo.path(), &["add", "a.txt"]);

    let output = run(repo.path(), &["--print-prompt", "--no-context"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(!stdout(&output).contains("<original-code>"));
}

#[test]
fn repo_flag_points_at_another_repository() {
    let repo = init_repo();
    write(repo.path(), "a.txt", "one\n");
    commit_all(repo.path(), "chore: add a");
    write(repo.path(), "a.txt", "two\n");
    git(repo.path(), &["add", "a.txt"]);

    let elsewhere = tempfile::tempdir().unwrap();
    let repo_arg = repo.path().to_string_lossy().into_owned();
    let output = run(elsewhere.path(), &["--print-prompt", "--repo", &repo_arg]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("+two"));
}

#[test]
fn autocommit_requires_staged_changes_before_authentication() {
    let repo = init_repo();
    write(repo.path(), "notes.txt", "local\n");
    let output = run(repo.path(), &["--autocommit"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no staged changes"));
    assert_eq!(
        git(repo.path(), &["status", "--porcelain"]),
        "?? notes.txt\n"
    );
}

#[test]
fn autocommit_rejects_incompatible_modes() {
    let repo = init_repo();
    for mode in ["--all", "--print-prompt", "--list-models"] {
        let output = run(repo.path(), &["-c", mode]);
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("cannot be used with"));
    }
}

#[test]
fn reports_unborn_and_detached_branches() {
    let repo = init_repo();
    let root = repo.path();
    git(root, &["symbolic-ref", "HEAD", "refs/heads/feature/new"]);
    write(root, "file", "first\n");
    let output = run(root, &["--print-prompt"]);
    assert!(stdout(&output).contains("Branch name: feature/new\n"));

    commit_all(root, "initial");
    git(root, &["checkout", "-q", "--detach"]);
    let hash = git(root, &["rev-parse", "--short", "HEAD"]);
    write(root, "file", "second\n");
    let output = run(root, &["--print-prompt"]);
    assert!(stdout(&output).contains(&format!("Branch name: detached at {hash}")));
}

#[cfg(unix)]
#[test]
fn never_reads_link_targets_for_patches_context_or_project_config() {
    use std::os::unix::fs::symlink;
    let repo = init_repo();
    let root = repo.path();
    let outside = tempfile::tempdir().unwrap();
    write(
        outside.path(),
        "data",
        r#"{"instructions":["EXTERNAL_MARKER"]}"#,
    );
    let target = outside.path().join("data");

    symlink("old", root.join("tracked")).unwrap();
    commit_all(root, "add link");
    fs::remove_file(root.join("tracked")).unwrap();
    for path in ["tracked", "untracked", ".gcm.json", ".commit-message.json"] {
        symlink(&target, root.join(path)).unwrap();
    }
    write(root, "regular", "actual change\n");
    let output = run(root, &["--print-prompt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("actual change"));
    assert!(out.contains("diff --git a/tracked"));
    assert!(!out.contains("EXTERNAL_MARKER"));
    assert!(!out.contains("// tracked"));
    assert!(!out.contains("diff --git a/untracked"));
}

#[test]
fn new_config_names_take_precedence_over_legacy_names() {
    let repo = init_repo();
    let root = repo.path();
    write(
        root,
        ".git/test-config/commit-message/config.json",
        r#"{"instructions":["old global"]}"#,
    );
    write(
        root,
        ".commit-message.json",
        r#"{"instructions":["old local"]}"#,
    );
    write(root, "a", "staged\n");
    git(root, &["add", "a"]);
    let old = stdout(&run(root, &["--print-prompt"]));
    assert!(old.contains("old global") && old.contains("old local"));
    write(
        root,
        ".git/test-config/gcm/config.json",
        r#"{"instructions":["new global"]}"#,
    );
    write(root, ".gcm.json", r#"{"instructions":["new local"]}"#);
    let new = stdout(&run(root, &["--print-prompt"]));
    assert!(new.contains("new global") && new.contains("new local"));
    assert!(!new.contains("old global") && !new.contains("old local"));
}

#[test]
fn prompt_respects_unicode_diff_and_context_limits() {
    let repo = init_repo();
    let root = repo.path();
    write(
        root,
        ".gcm.json",
        r#"{"maxDiffChars":80,"maxTotalChars":140,"maxContextChars":100}"#,
    );
    write(root, "first", "old\n");
    write(root, "second", "old\n");
    commit_all(root, "initial");
    for path in ["first", "second"] {
        write(root, path, &"π🦀\n".repeat(100));
    }
    let output = run(root, &["--print-prompt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    let (_, changes) = out.split_once("<changes>\n").unwrap();
    let (context, rest) = changes.split_once("<code-changes>").unwrap();
    let (_, diff) = rest.split_once("```diff\n").unwrap();
    let (diff, _) = diff.split_once("\n```").unwrap();
    assert!(context.contains("[context truncated]"));
    assert!(context.chars().count() <= 100);
    assert!(diff.chars().count() <= 140);
    assert_eq!(diff.matches("[diff truncated]").count(), 2);
}

#[test]
fn maintenance_commands_bypass_git_and_reject_generation_flags() {
    let elsewhere = tempfile::tempdir().unwrap();
    for command in ["update", "uninstall"] {
        let help = run(elsewhere.path(), &[command, "--help"]);
        assert!(help.status.success());
        assert!(stdout(&help).contains(&format!("gcm {command}")));
        let conflict = run(elsewhere.path(), &["--autocommit", command]);
        assert_eq!(conflict.status.code(), Some(2));
    }
}

#[test]
fn invalid_option_values_fail_before_repo_discovery() {
    let elsewhere = tempfile::tempdir().unwrap();
    for (flag, value) in [
        ("--temperature", "-0.1"),
        ("--temperature", "2.1"),
        ("--temperature", "NaN"),
        ("--max-tokens", "0"),
        ("--model", "  "),
        ("--instructions", ""),
    ] {
        let output = run(elsewhere.path(), &[flag, value, "--print-prompt"]);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains(flag));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn all_before_first_commit_shows_only_the_final_working_tree() {
    let repo = init_repo();
    let root = repo.path();
    write(root, "a", "staged version\n");
    git(root, &["add", "a"]);
    write(root, "a", "final version\n");
    write(root, "b", "untracked version\n");

    let output = run(root, &["-ap"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert_eq!(out.matches("diff --git a/a b/a").count(), 1);
    assert!(!out.contains("staged version"));
    assert!(out.contains("+final version"));
    assert!(out.contains("+untracked version"));
}

#[test]
fn no_untracked_keeps_the_selected_tracked_changes() {
    let repo = init_repo();
    let root = repo.path();
    write(root, "a", "base\n");
    commit_all(root, "initial");
    write(root, "b", "local only\n");
    let empty = run(root, &["-p", "--no-untracked"]);
    assert_eq!(empty.status.code(), Some(1));
    assert!(stderr(&empty).contains("omit --no-untracked"));

    write(root, "a", "edited\n");
    let fallback = run(root, &["-p", "--no-untracked"]);
    assert!(stdout(&fallback).contains("+edited"));
    assert!(!stdout(&fallback).contains("local only"));

    git(root, &["add", "a"]);
    write(root, "a", "latest\n");
    let staged = run(root, &["-p", "--no-untracked"]);
    assert!(stdout(&staged).contains("+edited"));
    assert!(!stdout(&staged).contains("latest"));
    let all = run(root, &["-ap", "--no-untracked"]);
    assert!(stdout(&all).contains("+latest"));
    assert!(!stdout(&all).contains("local only"));
}

#[test]
fn verbose_preview_reports_scope_and_overrides_on_stderr_only() {
    let repo = init_repo();
    let root = repo.path();
    write(root, "a", "change\n");
    git(root, &["add", "a"]);
    let plain = run(root, &["--staged", "--print-prompt"]);
    let verbose = run(
        root,
        &["-spv", "-m", "demo", "-t", "0", "--max-tokens", "23"],
    );
    assert!(verbose.status.success(), "{}", stderr(&verbose));
    assert_eq!(plain.stdout, verbose.stdout);
    assert!(plain.stderr.is_empty());
    assert!(stderr(&verbose).contains("staged changes only"));
    assert!(stderr(&verbose).contains("Model: demo (temperature 0, max tokens 23)"));
}

#[test]
fn repo_shortcut_handles_a_file_named_head() {
    let repo = init_repo();
    let root = repo.path();
    write(root, "HEAD", "old\n");
    commit_all(root, "initial");
    write(root, "HEAD", "edited\n");
    let elsewhere = tempfile::tempdir().unwrap();
    let output = run(
        elsewhere.path(),
        &["-C", root.join("HEAD").to_str().unwrap(), "-p"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("+edited"));
    assert!(stdout(&output).contains("// HEAD"));
}

#[test]
fn conventional_commits_default_to_on_and_can_be_overridden() {
    let repo = init_repo();
    let root = repo.path();
    write(root, "file", "change\n");
    git(root, &["add", "file"]);

    let check = |args: &[&str], enabled| {
        let output = run(root, args);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stdout(&output).contains("Conventional Commits"), enabled);
    };
    check(&["-p"], true);
    check(&["-p", "--no-conventional"], false);
    write(root, ".gcm.json", r#"{"conventional":false}"#);
    check(&["-p"], false);
    check(&["-p", "--conventional"], true);
    let conflict = run(root, &["-p", "--conventional", "--no-conventional"]);
    assert_eq!(conflict.status.code(), Some(2));
}

#[test]
fn excluded_files_and_secrets_never_reach_prompts_or_context() {
    let repo = init_repo();
    let root = repo.path();
    for path in [
        "tracked.txt",
        "private/file",
        "cache/app.lock",
        "plain",
        "config",
        "safe",
    ] {
        write(root, path, "old\n");
    }
    commit_all(root, "initial");
    write(root, ".gcmignore", "private/\n*.txt\n!keep.txt\n");
    for path in [
        "tracked.txt",
        "private/file",
        "cache/app.lock",
        "plain",
        ".env.local",
        "id_rsa",
        "credentials.json",
    ] {
        write(root, path, "HIDDEN_MARKER\n");
    }
    write(root, "config", concat!("API_KEY=", "HIDDEN_MARKER\n"));
    write(root, "safe", "public edit\n");
    write(root, "keep.txt", "kept\n");
    git(root, &["add", "."]);
    write(root, "other.key", "HIDDEN_MARKER\n");
    write(root, "notes.txt", "HIDDEN_MARKER\n");
    let args = ["--exclude", "*.lock", "--exclude", "plain"];
    for mode in ["-sp", "-ap"] {
        let output = run(root, &[&args[..], &[mode]].concat());
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(!stdout(&output).contains("HIDDEN_MARKER"));
        assert!(!stderr(&output).contains("HIDDEN_MARKER"));
        assert!(stderr(&output).contains("possible secret"));
        assert!(stdout(&output).contains("+public edit"));
        assert!(stdout(&output).contains("+kept"));
        assert!(!stdout(&output).contains("// private"));
    }
    let preview = run(root, &[&args[..], &["-a", "--preview", "--json"]].concat());
    let data: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(data["files"], serde_json::json!(["keep.txt", "safe"]));
    assert!(
        data["omitted"]
            .as_array()
            .unwrap()
            .contains(&".env.local".into())
    );
    assert!(!stdout(&preview).contains("public edit"));
}

#[test]
fn omitted_staged_files_do_not_trigger_untracked_fallback() {
    let repo = init_repo();
    let root = repo.path();
    write(root, ".env", "private\n");
    git(root, &["add", ".env"]);
    write(root, "other", "untracked\n");
    let out = run(root, &["-p"]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(stderr(&out).contains("filtering"));
}

#[test]
fn preview_allows_review_of_large_generated_files_without_full_content() {
    let repo = init_repo();
    write(
        repo.path(),
        "yarn.lock",
        &"autogenerated line\n".repeat(1200),
    );
    let output = run(repo.path(), &["-p", "--json"]);
    let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let prompt = data["prompt"].as_str().unwrap();
    assert!(prompt.contains("large generated file: +1200 -0"));
    assert!(!prompt.contains("autogenerated line"));
}

#[test]
fn default_prompt_requests_a_bulleted_body_unless_short_or_free_form() {
    let repo = init_repo();
    write(repo.path(), "file", "new\n");
    for args in [&["-p"][..], &["-p", "--detailed"]] {
        let output = run(repo.path(), args);
        assert!(output.status.success(), "{}", stderr(&output));
        let prompt = stdout(&output);
        assert!(prompt.contains("past-tense verb"));
        assert!(prompt.contains("navigation\n\n- Restored"));
        assert!(prompt.contains("3 to 5 bullets"));
    }
    for args in [["-p", "--short"], ["-p", "--no-conventional"]] {
        let output = run(repo.path(), &args);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(!stdout(&output).contains("past-tense verb"));
    }
}

#[test]
fn prompt_supports_requested_style_and_branch_context() {
    let repo = init_repo();
    let root = repo.path();
    git(
        root,
        &["symbolic-ref", "HEAD", "refs/heads/fix/ABC-123-login"],
    );
    write(root, "src/auth/login.rs", "new\n");
    let out = run(
        root,
        &["-p", "--type", "fix", "--language", "es", "--detailed"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let prompt = stdout(&out);
    for expected in [
        "Refs: ABC-123",
        "type `fix`",
        "message in es",
        "Include a body",
        "`auth` as the scope",
    ] {
        assert!(prompt.contains(expected), "{expected}");
    }
    let short = stdout(&run(root, &["-p", "--scope", "login", "--short"]));
    assert!(short.contains("scope `login`"));
    assert!(!short.contains("Refs: ABC-123"));
    assert!(short.contains("only a single subject line"));
    let blocked = run(root, &["-p", "-i", concat!("secret=", "HIDDEN_MARKER")]);
    assert!(!blocked.status.success());
    assert!(blocked.stdout.is_empty());
    assert!(!stderr(&blocked).contains("HIDDEN_MARKER"));
}

#[test]
fn config_init_and_completions_are_offline_and_non_destructive() {
    let repo = init_repo();
    let root = repo.path();
    assert!(run(root, &["init"]).status.success());
    write(
        root,
        ".gcm.json",
        r#"{"model":"custom","instructions":["one"]}"#,
    );
    assert!(!run(root, &["init"]).status.success());
    let output = run(root, &["config"]);
    let config: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(config["model"], "custom");
    assert_eq!(config["instructions"][0], "one");
    assert_eq!(config["conventional"], true);
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let output = run(root, &["completions", shell]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains("gcm"));
    }
}

#[test]
fn invalid_workflows_are_rejected_before_authentication() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["-I", "-c"][..],
        &["-I", "-a"],
        &["--edit", "--preview"],
        &["--amend", "--all"],
        &["--short", "--detailed"],
        &["--type", "bad type"],
        &["--scope", "bad)"],
        &["--count", "0"],
        &["--count", "6"],
        &["--count", "2", "-c"],
        &["--list-models", "--short"],
        &["--type", "fix", "--no-conventional"],
        &["update", "--check", "--local"],
    ] {
        let out = run(dir.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {}", stderr(&out));
    }
}

#[cfg(unix)]
fn isolated_auth(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gcm"));
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", dir.join("bin"))
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join(".config"))
        .env("XDG_CACHE_HOME", dir.join(".cache"))
        .env("GCM_GITHUB_CLIENT_ID", "");
    cmd
}

#[cfg(unix)]
#[test]
fn auth_commands_work_outside_repositories_and_preserve_other_logins() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    for args in [&["login"][..], &["logout"], &["auth", "status"]] {
        let output = isolated_auth(dir)
            .args(args)
            .arg("--help")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let missing = isolated_auth(dir)
        .args(["auth", "status"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("gcm login"));
    let no_input = isolated_auth(dir).arg("login").output().unwrap();
    assert!(stderr(&no_input).contains("Install GitHub Copilot CLI"));
    assert!(!stderr(&no_input).contains("[y/N]"));
    assert!(!dir.join(".local").exists());

    let external = ".config/github-copilot/apps.json";
    write(dir, external, "untouched");
    write(dir, ".config/gcm/config.json", "{}");
    let cache = if cfg!(target_os = "macos") {
        "Library/Caches/gcm"
    } else {
        ".cache/gcm"
    };
    for name in ["session", "models", "unrelated"] {
        write(dir, &format!("{cache}/{name}"), "placeholder");
    }
    for _ in 0..2 {
        let out = isolated_auth(dir).arg("logout").output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
    }
    assert!(!dir.join(cache).join("session").exists());
    assert!(!dir.join(cache).join("models").exists());
    assert!(dir.join(cache).join("unrelated").exists());
    assert_eq!(fs::read_to_string(dir.join(external)).unwrap(), "untouched");
    assert_eq!(
        fs::read_to_string(dir.join(".config/gcm/config.json")).unwrap(),
        "{}"
    );
    assert_eq!(
        fs::read_to_string(dir.join(".config/gcm/auth-state")).unwrap(),
        "signed-out\n"
    );
    let status = isolated_auth(dir)
        .args(["auth", "status"])
        .output()
        .unwrap();
    assert!(stderr(&status).contains("Not signed in"));
}

#[cfg(unix)]
#[test]
fn auth_input_errors_and_environment_overrides_never_print_secrets() {
    use std::io::Write;
    use std::process::Stdio;
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    for args in [
        &["login", "--with-token", "private-marker"][..],
        &["login", "--with-token=private-marker"],
    ] {
        let out = isolated_auth(dir).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(stderr(&out).contains("stdin"));
        assert!(!stderr(&out).contains("private-marker"));
        assert!(out.stdout.is_empty());
    }
    let mut child = isolated_auth(dir)
        .args(["login", "--with-token"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"private-marker\nsecond-line\n")
        .unwrap();
    let bad = child.wait_with_output().unwrap();
    assert!(!bad.status.success());
    assert!(stderr(&bad).contains("one non-empty"));
    assert!(bad.stdout.is_empty());
    assert!(!stderr(&bad).contains("private-marker"));
    assert!(!dir.join(".config/gcm/auth-state").exists());

    // A newline makes header construction fail locally, before network I/O.
    for args in [&["auth", "status"][..], &["logout"]] {
        let out = isolated_auth(dir)
            .args(args)
            .env("COPILOT_GITHUB_TOKEN", "private-marker\ninvalid")
            .env("GH_TOKEN", "unused\ninvalid")
            .output()
            .unwrap();
        assert!(stderr(&out).contains("$COPILOT_GITHUB_TOKEN"));
        assert!(!stderr(&out).contains("private-marker"));
        assert!(!stdout(&out).contains("private-marker"));
    }
}

#[cfg(unix)]
fn fake_copilot(dir: &Path) -> Command {
    use std::os::unix::fs::PermissionsExt;
    if !dir.join("bin/copilot").exists() {
        write(dir, "bin/copilot", include_str!("fixtures/copilot.py"));
        write(
            dir,
            "bin/gh",
            "#!/bin/sh\ntouch \"$HOME/gh-called\"\nexit 1\n",
        );
        for file in ["bin/copilot", "bin/gh"] {
            fs::set_permissions(dir.join(file), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let mut cmd = isolated_auth(dir);
    cmd.env("PATH", format!("{}/bin:/usr/bin:/bin", dir.display()));
    cmd
}

#[cfg(unix)]
#[test]
fn browser_login_uses_copilot_for_status_models_and_generation() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    write(dir, ".config/gcm/auth-state", "signed-out");
    let out = fake_copilot(dir)
        .env("GH_TOKEN", "invalid\nheader")
        .arg("login")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("$GH_TOKEN still takes priority"));
    assert!(stdout(&out).contains("@example via GitHub Copilot CLI"));
    assert_eq!(fs::read_to_string(dir.join("login-args")).unwrap(), "login");
    assert_eq!(
        fs::read_to_string(dir.join(".config/gcm/auth-state")).unwrap(),
        "copilot-cli\n"
    );

    for (args, expected) in [
        (&["auth", "status"][..], "@example"),
        (&["models", "--json"], "sample-model"),
        (&["doctor"], "Selected model auto"),
    ] {
        let out = fake_copilot(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(stdout(&out).contains(expected), "{}", stdout(&out));
    }

    let repo = dir.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    write(&repo, "change.txt", "sample edit\n");
    write(&repo, "private.txt", "private content\n");
    git(&repo, &["add", "."]);
    for model in ["auto", "sample-model"] {
        let mut command = fake_copilot(dir);
        command
            .current_dir(&repo)
            .args(["--staged", "--exclude", "private.txt"]);
        if model != "auto" {
            command
                .args(["--model", model])
                .env("EXPECTED_MODEL", model);
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(stdout(&out).contains("fix: correct sample edit"));
        fs::remove_file(dir.join("deleted")).unwrap();
    }
    assert!(
        fake_copilot(dir)
            .arg("logout")
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = fake_copilot(dir).args(["auth", "status"]).output().unwrap();
    assert!(stderr(&out).contains("Not signed in"));
    assert!(!dir.join("gh-called").exists());
}

#[cfg(unix)]
#[test]
fn failed_or_cancelled_browser_login_never_switches_accounts() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    write(dir, ".config/gcm/auth-state", "signed-out");
    for (name, value) in [
        ("CANCEL_LOGIN", "1"),
        ("NO_MODELS", "1"),
        ("AUTH_KIND", "gh-cli"),
    ] {
        let out = fake_copilot(dir)
            .args(["login", "--device-code"])
            .env(name, value)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert_eq!(
            fs::read_to_string(dir.join("login-args")).unwrap(),
            "login --device-code"
        );
        assert_eq!(
            fs::read_to_string(dir.join(".config/gcm/auth-state")).unwrap(),
            "signed-out"
        );
        assert!(!dir.join("gh-called").exists());
    }
    let conflict = fake_copilot(dir)
        .args(["login", "--device-code", "--with-token"])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn login_and_status_find_a_local_install_without_changing_path() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let mut cmd = fake_copilot(dir);
    fs::create_dir_all(dir.join(".local/bin")).unwrap();
    fs::rename(dir.join("bin/copilot"), dir.join(".local/bin/copilot")).unwrap();
    let result = cmd.args(["login", "--device-code"]).output().unwrap();
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(
        fs::read_to_string(dir.join("login-args")).unwrap(),
        "login --device-code"
    );
    let status = isolated_auth(dir)
        .env("PATH", "/usr/bin:/bin")
        .args(["auth", "status"])
        .output()
        .unwrap();
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(stdout(&status).contains("@example via GitHub Copilot CLI"));
}
