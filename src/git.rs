use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::worktree;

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
pub struct ChangeOptions {
    pub staged_only: bool,
    pub all: bool,
    pub include_context: bool,
    pub max_diff_chars: usize,
    pub max_total_chars: usize,
}

#[derive(Debug)]
pub struct CollectedChanges {
    pub diff: String,
    pub context_files: Vec<ContextFile>,
    pub file_count: usize,
}

pub fn discover(path: &Path) -> Result<Repo> {
    let path = if path.is_file() {
        path.parent().unwrap_or_else(|| Path::new("."))
    } else {
        path
    };

    let root = run_git(path, &["rev-parse", "--show-toplevel"])
        .with_context(|| format!("not a git repository: {}", path.display()))?;
    let root = PathBuf::from(root.trim());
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

    pub fn commit(self, root: &Path, message: &str) -> Result<()> {
        if self != Self::capture(root)? {
            bail!(
                "HEAD or the staged files changed during generation. Review git status and rerun gcm --autocommit"
            );
        }

        // Pass the entire message as one literal argument. Keep Git's normal
        // hooks, signing settings and diagnostics.
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["commit", "--quiet", "-m", message])
            .status()
            .context("failed to run git commit")?;
        if !status.success() {
            bail!("git commit failed ({status})");
        }
        Ok(())
    }
}

pub fn collect_changes(root: &Path, options: ChangeOptions) -> Result<CollectedChanges> {
    let has_head = has_head(root);
    let staged_paths = list_paths(root, &["diff", "--cached", "--name-only", "-z"])?;
    let has_staged = !staged_paths.is_empty();

    let mut use_index_context = false;
    let mut diff = if options.staged_only {
        if !has_staged {
            bail!("no staged changes");
        }
        use_index_context = true;
        run_git(root, &["diff", "--cached", "--no-color", "--no-ext-diff"])?
    } else if options.all {
        if has_head {
            run_git(root, &["diff", "HEAD", "--no-color", "--no-ext-diff"])?
        } else {
            combine_diffs(root)?
        }
    } else if has_staged {
        use_index_context = true;
        run_git(root, &["diff", "--cached", "--no-color", "--no-ext-diff"])?
    } else if has_head {
        run_git(root, &["diff", "HEAD", "--no-color", "--no-ext-diff"])?
    } else {
        combine_diffs(root)?
    };

    let include_untracked = !options.staged_only && (options.all || !has_staged);
    if include_untracked {
        let untracked = untracked_patches(root)?;
        if !untracked.is_empty() {
            if !diff.is_empty() && !diff.ends_with('\n') {
                diff.push('\n');
            }
            diff.push_str(&untracked);
        }
    }

    if diff.trim().is_empty() {
        return Ok(CollectedChanges {
            diff: String::new(),
            context_files: Vec::new(),
            file_count: 0,
        });
    }

    let sections = split_diff_sections(&diff);
    let file_count = sections.len();
    let diff = truncate_diff(&sections, options.max_diff_chars, options.max_total_chars);

    let context_files = if options.include_context {
        collect_context(root, use_index_context, has_head)
    } else {
        Vec::new()
    };

    Ok(CollectedChanges {
        diff,
        context_files,
        file_count,
    })
}

pub fn user_name(root: &Path) -> Option<String> {
    run_git(root, &["config", "user.name"])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn recent_commits(root: &Path, author: Option<&str>) -> Vec<String> {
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

fn combine_diffs(root: &Path) -> Result<String> {
    let parts = vec![
        run_git(root, &["diff", "--cached", "--no-color", "--no-ext-diff"])?,
        run_git(root, &["diff", "--no-color", "--no-ext-diff"])?,
    ];
    Ok(parts
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

fn collect_context(root: &Path, use_index: bool, has_head: bool) -> Vec<ContextFile> {
    let mut paths = Vec::new();
    if use_index {
        if let Ok(found) = list_paths(
            root,
            &["diff", "--cached", "--name-only", "--diff-filter=M", "-z"],
        ) {
            paths.extend(found);
        }
    } else if has_head {
        if let Ok(found) = list_paths(
            root,
            &["diff", "HEAD", "--name-only", "--diff-filter=M", "-z"],
        ) {
            paths.extend(found);
        }
    } else {
        if let Ok(found) = list_paths(
            root,
            &["diff", "--cached", "--name-only", "--diff-filter=M", "-z"],
        ) {
            paths.extend(found);
        }
        if let Ok(found) = list_paths(root, &["diff", "--name-only", "--diff-filter=M", "-z"]) {
            paths.extend(found);
        }
    }

    paths.sort();
    paths.dedup();

    let mut files = Vec::new();
    for path in paths {
        let content = if use_index {
            run_git(root, &["show", &format!(":{path}")]).ok()
        } else {
            read_text_file(root, Path::new(&path))
        };

        let Some(content) = content else {
            continue;
        };
        if content.len() > MAX_CONTEXT_FILE_SIZE as usize || content.contains('\0') {
            continue;
        }
        if !content.trim().is_empty() {
            files.push(ContextFile { path, content });
        }
    }
    files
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

fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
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

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn split_diff_sections(diff: &str) -> Vec<String> {
    let mut sections = Vec::new();
    let mut current = String::new();

    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") && !current.is_empty() {
            sections.push(std::mem::take(&mut current));
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        sections.push(current);
    }

    sections
}

fn truncate_diff(sections: &[String], max_diff_chars: usize, max_total_chars: usize) -> String {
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
            remaining_budget -= limit;
        } else {
            output.push_str(section);
            remaining_budget -= section.chars().count();
        }
    }

    output
}

fn untracked_patches(root: &Path) -> Result<String> {
    let output = run_git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut patches = String::new();

    for relative in output.split('\0').filter(|path| !path.is_empty()) {
        let Ok(Some(file)) = worktree::open_regular(root, Path::new(relative)) else {
            continue;
        };
        let metadata = match file.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };

        if metadata.len() > MAX_UNTRACKED_FILE_SIZE {
            patches.push_str(&format!(
                "diff --git a/{relative} b/{relative}\nnew file mode 100644\n--- /dev/null\n+++ b/{relative}\n\\ File too large to diff ({} KB)\n",
                metadata.len() / 1024
            ));
            continue;
        }

        let mut bytes = Vec::new();
        if file
            .take(MAX_UNTRACKED_FILE_SIZE + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > MAX_UNTRACKED_FILE_SIZE as usize
        {
            continue;
        }

        if bytes.iter().take(8000).any(|byte| *byte == 0) {
            patches.push_str(&format!(
                "diff --git a/{relative} b/{relative}\nnew file mode 100644\nBinary files /dev/null and b/{relative} differ\n"
            ));
            continue;
        }

        let content = String::from_utf8_lossy(&bytes);
        let ends_with_newline = content.ends_with('\n');
        let lines: Vec<&str> = content.split('\n').collect();
        let line_count = if content.is_empty() {
            0
        } else if ends_with_newline {
            lines.len().saturating_sub(1)
        } else {
            lines.len()
        };

        patches.push_str(&format!(
            "diff --git a/{relative} b/{relative}\nnew file mode 100644\n--- /dev/null\n+++ b/{relative}\n"
        ));
        if line_count > 0 {
            patches.push_str(&format!("@@ -0,0 +1,{line_count} @@\n"));
            for line in lines.iter().take(line_count) {
                patches.push('+');
                patches.push_str(line);
                patches.push('\n');
            }
        }
        if !ends_with_newline && !content.is_empty() {
            patches.push_str("\\ No newline at end of file\n");
        }
    }

    Ok(patches)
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
        let patch = untracked_patches(dir.path()).unwrap();
        assert!(patch.contains("diff --git a/empty.txt b/empty.txt"));
        assert!(!patch.contains("@@"));
    }
}
