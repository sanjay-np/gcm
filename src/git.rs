use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::{privacy, worktree};

const MAX_UNTRACKED_FILE_SIZE: u64 = 1024 * 1024;
const MAX_CONTEXT_FILE_SIZE: u64 = 512 * 1024;

#[derive(Debug, Clone)]
pub struct Repo {
    pub root: PathBuf,
    pub name: String,
    pub branch: String,
}

#[derive(Debug, Clone)]
pub struct ContextFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ChangeOptions<'a> {
    pub exclude: &'a [String],
    pub amend: bool,
    pub max_context_chars: usize,
    pub staged_only: bool,
    pub all: bool,
    pub no_untracked: bool,
    pub include_context: bool,
    pub max_diff_chars: usize,
    pub max_total_chars: usize,
}

#[derive(Debug, Clone)]
pub struct CollectedChanges {
    pub diff: String,
    pub context_files: Vec<ContextFile>,
    pub paths: Vec<String>,
    pub omitted: Vec<String>,
    pub staged_only: bool,
}

impl CollectedChanges {
    // Tuning the prompt or retrying must never pick up new files or switch
    // from staged changes to the working tree while waiting for Copilot.
    pub fn shrink_diff(&mut self, per_file: usize, total: usize) {
        if self.diff.len() > per_file.min(total) {
            let sections = split_diff_sections(&self.diff);
            self.diff = truncate_diff(&sections, per_file, total);
        }
    }
}

pub fn discover(path: &Path) -> Result<Repo> {
    let path = if path.is_file() {
        path.parent().unwrap_or_else(|| Path::new("."))
    } else {
        path
    };

    let root = run_git(path, &["rev-parse", "--show-toplevel"])
        .with_context(|| format!("not a git repository: {}", path.display()))?;
    let root = PathBuf::from(root.trim_end_matches(['\r', '\n']));
    if root.as_os_str().is_empty() {
        bail!("not a git repository: {}", path.display());
    }

    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());

    let branch = run_git(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|value| value.trim().to_string())
        .or_else(|_| {
            run_git(&root, &["rev-parse", "--short", "HEAD"])
                .map(|value| format!("detached at {}", value.trim()))
        })?;

    Ok(Repo { root, name, branch })
}

#[derive(PartialEq, Eq)]
pub struct CommitState {
    branch: Option<String>,
    head: Option<String>,
    tree: String,
}

impl CommitState {
    pub fn capture(root: &Path) -> Result<Self> {
        Ok(Self {
            // Detached HEAD has no branch. An unborn branch has no commit.
            branch: run_git(root, &["symbolic-ref", "--quiet", "HEAD"]).ok(),
            head: run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok(),
            tree: run_git(root, &["write-tree"])?,
        })
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        if *self != Self::capture(root)? {
            bail!(
                "HEAD or the staged files changed during generation. Review git status and rerun gcm with the original options"
            );
        }

        Ok(())
    }

    pub fn commit(self, root: &Path, message: &str, amend: bool) -> Result<()> {
        self.verify(root)?;
        // Pass the entire message as one literal argument. Keep Git's normal
        // hooks, signing settings and diagnostics.
        let mut git = Command::new("git");
        git.arg("-C").arg(root).args(["commit", "--quiet"]);
        if amend {
            git.args(["--amend", "--only"]);
        }
        let status = git
            .args(["-m", message])
            .stdout(std::io::stderr())
            .status()
            .context("failed to run git commit")?;
        if !status.success() {
            bail!("git commit failed ({status})");
        }
        Ok(())
    }
}

pub fn collect_changes(root: &Path, options: ChangeOptions<'_>) -> Result<CollectedChanges> {
    let filter = privacy::Filter::load(root, options.exclude)?;
    let staged_only = !options.amend
        && !options.all
        && !run_git(root, &["diff", "--cached", "--name-only", "-z", "--"])?.is_empty();
    if options.staged_only && !options.amend && !staged_only {
        bail!("no staged changes. Stage files with `git add <path>` first");
    }

    let empty_tree = || {
        run_git(root, &["hash-object", "-t", "tree", "--stdin"]).map(|out| out.trim().to_owned())
    };
    let base = if options.amend {
        let parents = run_git(root, &["log", "-1", "--format=%P", "HEAD", "--"])
            .context("--amend requires an existing commit")?;
        match parents.split_whitespace().next() {
            Some(parent) => parent.to_owned(),
            None => empty_tree()?,
        }
    } else if staged_only {
        "--cached".to_owned()
    } else if has_head(root) {
        "HEAD".to_owned()
    } else {
        empty_tree()?
    };

    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--no-renames",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        &base,
    ];
    if options.amend {
        args.push("HEAD");
    }
    let mut names = args.clone();
    names.extend(["--name-status", "-z", "--"]);
    let paths = list_paths(root, &names)?;
    let mut changes = CollectedChanges {
        diff: String::new(),
        context_files: vec![],
        paths: vec![],
        omitted: vec![],
        staged_only,
    };
    let mut tracked = Vec::new();
    let (pairs, extra) = paths.as_chunks::<2>();
    if !extra.is_empty() {
        bail!("unexpected git diff status");
    }
    for pair in pairs {
        if pair[0] == "U" {
            bail!("resolve merge conflicts before generating a message");
        }
        if filter.excluded(&pair[1]) {
            changes.omitted.push(pair[1].clone());
        } else {
            tracked.push((&pair[0], &pair[1]));
        }
    }
    let mut untracked = Vec::new();
    if !staged_only && !options.no_untracked && !options.amend {
        for path in list_paths(root, &["ls-files", "--others", "--exclude-standard", "-z"])? {
            if filter.excluded(&path) {
                changes.omitted.push(path);
            } else {
                untracked.push(path);
            }
        }
    }

    let mut remaining = tracked.len() + untracked.len();
    let mut context_left = options.max_context_chars;
    let mut diff_left = options.max_total_chars;
    let mut add = |path: &str, patch: &str, modified: bool| {
        let share = (diff_left / remaining)
            .max(1)
            .min(diff_left)
            .min(options.max_diff_chars);
        remaining -= 1;
        if share == 0 {
            changes.omitted.push(path.to_owned());
            return;
        }
        let summary = generated_summary(path, patch);
        let patch = summary.as_deref().unwrap_or(patch);
        let context =
            if options.include_context && modified && summary.is_none() && context_left > 0 {
                context_file(root, path, staged_only, options.amend)
            } else {
                None
            };
        if privacy::looks_sensitive(patch)
            || context.as_deref().is_some_and(privacy::looks_sensitive)
        {
            eprintln!("warning: omitted {path:?} from the prompt (possible secret)");
            changes.omitted.push(path.to_owned());
            return;
        }
        if let Some(content) = context {
            context_left = context_left.saturating_sub(content.chars().count());
            changes.context_files.push(ContextFile {
                path: path.to_owned(),
                content,
            });
        }
        changes.paths.push(path.to_owned());
        diff_left -= append_section(&mut changes.diff, patch, share);
    };

    // Limit the number of patches resident at once. Verify Git's actual paths
    // so a concurrent rename or directory replacement cannot bypass filtering.
    args.extend(["--patch-with-raw", "-z", "--"]);
    for batch in tracked.chunks(24) {
        let mut command = args.clone();
        command.extend(batch.iter().map(|(_, path)| path.as_str()));
        let output = run_git(root, &command)?;
        let (raw, patches) = output
            .split_once("\0\0")
            .context("changes moved during collection. Rerun gcm")?;
        let mut entries = raw.split('\0');
        let mut sections = split_diff_sections(patches).into_iter();
        for (status, path) in batch {
            let header = entries.next().context("missing Git change status")?;
            if entries.next() != Some(path.as_str()) || !header.ends_with(status.as_str()) {
                bail!("files changed during collection. Review git status and rerun gcm");
            }
            let section = sections.next().context("missing Git patch")?;
            if status.as_str() == "T" {
                let new_file = sections.next().context("missing type change patch")?;
                add(path, &format!("{section}{new_file}"), false);
            } else {
                add(path, section, status.as_str() == "M");
            }
        }
        if entries.next().is_some() || sections.next().is_some() {
            bail!("unexpected Git patch. Review git status and rerun gcm");
        }
    }
    for path in untracked {
        if let Some(patch) = untracked_patch(root, &path) {
            add(&path, &patch, false);
        }
    }
    Ok(changes)
}

fn generated_summary(path: &str, patch: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    if patch.len() < 16_384
        || !(matches!(file, "package-lock.json" | "pnpm-lock.yaml" | "go.sum")
            || file.ends_with(".lock")
            || file.contains(".generated.")
            || file.contains(".min.")
            || file.ends_with(".map")
            || file.ends_with(".pb.go"))
    {
        return None;
    }
    let mut added = 0;
    let mut removed = 0;
    for line in patch.lines().skip_while(|line| !line.starts_with("@@")) {
        added += usize::from(line.starts_with('+'));
        removed += usize::from(line.starts_with('-'));
    }
    Some(format!(
        "diff --git a/{path} b/{path}\n[large generated file: +{added} -{removed} lines]\n"
    ))
}

fn context_file(root: &Path, path: &str, index: bool, amend: bool) -> Option<String> {
    let content = if index || amend {
        let revision = if amend { "HEAD" } else { "" };
        let object = format!("{revision}:{path}");
        let size = run_git(root, &["cat-file", "-s", &object])
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        if size > MAX_CONTEXT_FILE_SIZE {
            return None;
        }
        run_git(root, &["cat-file", "blob", &object]).ok()?
    } else {
        read_text_file(root, Path::new(path))?
    };
    (content.len() <= MAX_CONTEXT_FILE_SIZE as usize
        && !content.contains('\0')
        && !content.trim().is_empty())
    .then_some(content)
}

pub fn user_name(root: &Path) -> Option<String> {
    run_git(root, &["config", "user.name"])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn recent_commits(root: &Path, author: Option<&str>, amend: bool) -> Vec<String> {
    let mut args = vec![
        "log",
        "-n",
        "5",
        "--no-show-signature",
        "--pretty=format:%s",
    ];
    if let Some(author) = author {
        args.push("--author");
        args.push(author);
    }

    if amend {
        args.extend(["HEAD^", "--"]);
    }
    match run_git(root, &args) {
        Ok(output) => output
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .take(5)
            .map(ToString::to_string)
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn read_text_file(root: &Path, path: &Path) -> Option<String> {
    let file = worktree::open_regular(root, path).ok()??;
    if file.metadata().ok()?.len() > MAX_CONTEXT_FILE_SIZE {
        return None;
    }
    let mut buffer = Vec::new();
    file.take(MAX_CONTEXT_FILE_SIZE + 1)
        .read_to_end(&mut buffer)
        .ok()?;
    Some(String::from_utf8_lossy(&buffer).into_owned())
}

fn list_paths(root: &Path, args: &[&str]) -> Result<Vec<String>> {
    let output = run_git(root, args)?;
    Ok(output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect())
}

fn has_head(root: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

pub fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-c")
        .arg("core.quotepath=false")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .context("failed to run git; is git installed and on PATH?")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }

    Ok(String::from_utf8(output.stdout)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

fn split_diff_sections(diff: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut start = 0;
    for (newline, _) in diff.match_indices("\ndiff --git ") {
        sections.push(&diff[start..=newline]);
        start = newline + 1;
    }
    if start < diff.len() {
        sections.push(&diff[start..]);
    }
    sections
}

fn truncate_diff(
    sections: &[impl AsRef<str>],
    max_diff_chars: usize,
    max_total_chars: usize,
) -> String {
    let mut output = String::new();
    let mut remaining_budget = max_total_chars;

    for (index, section) in sections.iter().enumerate() {
        if remaining_budget == 0 {
            break;
        }

        // Count the truncation marker as part of the file's share.
        let remaining_sections = sections.len() - index;
        let fair_share = (remaining_budget / remaining_sections).max(1);
        let limit = max_diff_chars.min(fair_share);
        remaining_budget -= append_section(&mut output, section.as_ref(), limit);
    }
    output
}

fn append_section(output: &mut String, section: &str, limit: usize) -> usize {
    if let Some((offset, _)) = section.char_indices().nth(limit) {
        const MARKER: &str = "\n... [diff truncated]\n";
        let prefix = &section[..offset];
        if limit > MARKER.len() {
            output.extend(prefix.chars().take(limit - MARKER.len()));
            output.push_str(MARKER);
        } else {
            // Even the marker would crowd out the entire diff.
            output.push_str(prefix);
        }
        limit
    } else {
        output.push_str(section);
        section.chars().count()
    }
}

fn untracked_patch(root: &Path, relative: &str) -> Option<String> {
    let file = worktree::open_regular(root, Path::new(relative)).ok()??;
    let metadata = file.metadata().ok()?;
    let mut patches = String::new();
    if metadata.len() > MAX_UNTRACKED_FILE_SIZE {
        patches.push_str(&format!(
                "diff --git a/{relative} b/{relative}\nnew file mode 100644\n--- /dev/null\n+++ b/{relative}\n\\ File too large to diff ({} KB)\n",
                metadata.len() / 1024
            ));
        return Some(patches);
    }

    let mut bytes = Vec::new();
    if file
        .take(MAX_UNTRACKED_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_UNTRACKED_FILE_SIZE as usize
    {
        return None;
    }

    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        patches.push_str(&format!(
                "diff --git a/{relative} b/{relative}\nnew file mode 100644\nBinary files /dev/null and b/{relative} differ\n"
            ));
        return Some(patches);
    }

    let content = String::from_utf8_lossy(&bytes);
    let ends_with_newline = content.ends_with('\n');
    let line_count = content.split_terminator('\n').count();

    patches.push_str(&format!(
            "diff --git a/{relative} b/{relative}\nnew file mode 100644\n--- /dev/null\n+++ b/{relative}\n"
        ));
    if line_count > 0 {
        patches.push_str(&format!("@@ -0,0 +1,{line_count} @@\n"));
        for line in content.split_terminator('\n') {
            patches.push('+');
            patches.push_str(line);
            patches.push('\n');
        }
    }
    if !ends_with_newline && !content.is_empty() {
        patches.push_str("\\ No newline at end of file\n");
    }
    Some(patches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn splits_diff_sections_on_headers() {
        let diff = "diff --git a/a b/a\n--- a/a\n+++ b/a\n+diff --git not a header\n\ndiff --git a/b b/b\n--- a/b\n+++ b/b\n+x\n";
        let sections = split_diff_sections(diff);
        assert_eq!(sections.len(), 2);
        assert!(sections[0].contains("not a header"));
        assert!(sections[1].contains("+x"));
    }

    #[test]
    fn truncates_each_section() {
        let sections = vec!["a".repeat(80), "b".repeat(80)];
        let output = truncate_diff(&sections, 40, 100);
        assert_eq!(output.matches("... [diff truncated]").count(), 2);
        assert_eq!(output.chars().count(), 80);
    }

    #[test]
    fn truncates_total_output_even_for_tiny_budgets() {
        let sections = vec!["α".repeat(100), "b".repeat(100), "🦀".repeat(100)];
        for limit in 0..=300 {
            let output = truncate_diff(&sections, 100, limit);
            assert_eq!(output.chars().count(), limit);
        }
    }

    #[test]
    fn fair_share_keeps_later_files() {
        let sections = vec!["a".repeat(100), "b".repeat(10), "c".repeat(100)];
        let output = truncate_diff(&sections, 100, 90);
        assert!(output.starts_with("aaaaaaaa"));
        assert!(output.contains("bbbbbbbbbb"));
        assert!(output.contains(&"c".repeat(28)));
        assert_eq!(output.chars().count(), 90);
    }

    #[test]
    fn smaller_model_limits_preserve_the_original_file_selection() {
        let sections = vec![
            format!("diff --git a/a b/a\n+{}\n", "π".repeat(200)),
            format!("diff --git a/b b/b\n+{}\n", "x".repeat(200)),
        ];
        let mut changes = CollectedChanges {
            diff: truncate_diff(&sections, 180, 300),
            context_files: vec![],
            paths: vec![],
            omitted: vec![],
            staged_only: true,
        };
        for (per_file, total) in [(130, 250), (100, 220), (80, 120)] {
            changes.shrink_diff(per_file, total);
            assert_eq!(changes.diff, truncate_diff(&sections, per_file, total));
        }
    }

    #[test]
    fn handles_empty_untracked_file() {
        let dir = tempfile::tempdir().unwrap();
        let status = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(status.success());
        let path = dir.path().join("empty.txt");
        fs::write(&path, "").unwrap();
        let patch = untracked_patch(dir.path(), "empty.txt").unwrap();
        assert!(patch.contains("diff --git a/empty.txt b/empty.txt"));
        assert!(!patch.contains("@@"));
    }
}
