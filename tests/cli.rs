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
    Command::new(env!("CARGO_BIN_EXE_commit-message"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run commit-message")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_works() {
    let output = Command::new(env!("CARGO_BIN_EXE_commit-message"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(stdout(&output).contains("commit-message"));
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
        ".commit-message.json",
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
