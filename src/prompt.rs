use crate::git::ContextFile;

pub struct Prompt {
    pub system: String,
    pub user: String,
}

impl Prompt {
    pub fn debug(&self) -> String {
        format!(
            "=== SYSTEM ===\n{}\n\n=== USER ===\n{}\n",
            self.system, self.user
        )
    }
}

pub struct PromptOptions<'a> {
    pub repo_name: &'a str,
    pub branch: &'a str,
    pub repo_commits: &'a [String],
    pub user_commits: &'a [String],
    pub diff: &'a str,
    pub context_files: &'a [ContextFile],
    pub instructions: &'a [String],
    pub conventional: bool,
    pub max_context_chars: usize,
}

const SYSTEM: &str = r#"You are an AI programming assistant, helping a software developer to come with the best git commit message for their code changes.
You excel in interpreting the purpose behind code changes to craft succinct, clear commit messages that adhere to the repository's guidelines.

# First, think step-by-step:
1. Analyze the CODE CHANGES thoroughly to understand what's been modified.
2. Use the ORIGINAL CODE to understand the context of the CODE CHANGES. Use the line numbers to map the CODE CHANGES to the ORIGINAL CODE.
3. Identify the purpose of the changes to answer the *why* for the commit messages, also considering the optionally provided RECENT USER COMMITS.
4. Review the provided RECENT REPOSITORY COMMITS to identify established commit message conventions. Focus on the format and style, ignoring commit-specific details like refs, tags, and authors.
5. Generate a thoughtful and succinct commit message for the given CODE CHANGES. Follow the repository's writing conventions unless the requested message format overrides them.
6. Remove any meta information like issue references, tags, or author names from the commit message. Only include a reference when explicitly requested in custom instructions.
7. Now only show your message, wrapped with a single markdown ```text codeblock! Include the full requested message and no commentary outside the code block."#;

const CONVENTIONAL_INSTRUCTION: &str = "Follow Conventional Commits even if recent commits use a different style. Start with `type: description` or `type(scope): description`, for example `fix(cli): handle missing input`. For breaking changes, add ! before the colon. Use a concise imperative subject under 72 characters with no final period. Separate any body or footers from the subject with a blank line.";

const BULLET_INSTRUCTION: &str = "Include a body after exactly one blank line. Summarize distinct changes as consecutive, unindented bullet points starting with `- `. Use one complete sentence per line, starting with a capitalized past-tense verb such as Added, Fixed or Improved and ending with a period. Use the requested language. One bullet is enough for a small change. For broader changes, aim for 3 to 5 bullets. Include only facts supported by the diff. Put any requested footers after a blank line.";

const FORMAT_EXAMPLE: &str =
    "Use this example for formatting only. Choose the type and content from the actual changes.
```text
fix: preserve search filters during navigation

- Restored the selected filters when users returned to the results page.
- Added a regression test for back navigation.
```";

pub fn customize(
    cli: &crate::Cli,
    repo: &crate::Repo,
    changes: &crate::CollectedChanges,
    config: &mut crate::Config,
) {
    use std::collections::BTreeSet;
    let instructions = &mut config.instructions;
    if cli.short {
        instructions.push("Return only a single subject line without a body or footers.".into());
    } else if cli.bulleted_body(config.conventional) {
        instructions.push(BULLET_INSTRUCTION.into());
        if config.conventional {
            instructions.push(FORMAT_EXAMPLE.into());
        }
        if cli.detailed {
            instructions.push("Explain the motivation and impact of each change in the bullets when supported by the diff.".into());
        }
    }
    if let Some(language) = &cli.language {
        instructions.push(format!(
            "Write the message in {language}. Keep Conventional Commit types in English."
        ));
    }
    if let Some(kind) = &cli.kind {
        instructions.push(format!("Use exactly the commit type `{kind}`."));
    }
    let areas: BTreeSet<_> = changes
        .paths
        .iter()
        .filter_map(|p| {
            let mut parts = p.split('/');
            let first = parts.next()?;
            let second = parts.next()?;
            if matches!(
                first,
                "src" | "lib" | "apps" | "packages" | "services" | "crates"
            ) {
                Some(second.split('.').next()?)
            } else {
                Some(first)
            }
        })
        .collect();
    if areas.len() >= 3
        && (cli.verbose || cli.interactive || std::io::IsTerminal::is_terminal(&std::io::stderr()))
    {
        eprintln!(
            "Changes span {} areas. Consider splitting unrelated changes into separate commits.",
            areas.len()
        );
    }
    if let Some(scope) = &cli.scope {
        instructions.push(format!("Use exactly the commit scope `{scope}`."));
    } else if config.conventional
        && areas.len() == 1
        && let Some(area) = areas.first()
        && !matches!(*area, "main" | "lib" | "index" | "mod")
        && crate::message::valid_type(area)
    {
        instructions.push(format!(
            "Use `{area}` as the scope if it describes the whole change."
        ));
    }
    if config.conventional {
        let removed_api = changes.diff.lines().any(|line| {
            line.strip_prefix('-').is_some_and(|s| {
                [
                    "pub fn ",
                    "pub struct ",
                    "pub enum ",
                    "export ",
                    "public ",
                    "pub trait ",
                ]
                .iter()
                .any(|prefix| s.trim_start().starts_with(prefix))
            })
        });
        if removed_api {
            instructions.push("A public declaration was removed or changed. Check caller compatibility and use ! if this breaks the public API.".into());
            if cli.verbose || cli.interactive {
                eprintln!(
                    "Public declaration changed. Check whether this needs a breaking change marker (!)."
                );
            }
        } else {
            instructions.push("Check for incompatible public API or behavior changes. Use ! only for a genuine breaking change.".into());
        }
    }
    let issue = regex::Regex::new(r"(?:^|/)([A-Z][A-Z0-9]*-\d+|#?\d+)(?:[-_/]|$)").unwrap();
    if let Some(capture) = issue.captures(&repo.branch) {
        let id = &capture[1];
        let issue = if id.bytes().all(|b| b.is_ascii_digit()) {
            format!("#{id}")
        } else {
            id.to_owned()
        };
        if cli.verbose || cli.interactive {
            eprintln!("Branch issue: {issue}");
        }
        if !cli.short {
            instructions.push(format!(
                "Add a `Refs: {issue}` footer for the branch issue after a blank line."
            ));
        }
    }
}

pub fn build(options: &PromptOptions<'_>) -> Prompt {
    let mut user = String::new();

    user.push_str("<repository-context>\n");
    user.push_str("# REPOSITORY DETAILS:\n");
    user.push_str(&format!("Repository name: {}\n", options.repo_name));
    user.push_str(&format!("Branch name: {}\n", options.branch));
    user.push_str("</repository-context>\n");

    if !options.user_commits.is_empty() {
        user.push_str("<user-commits>\n");
        user.push_str("# RECENT USER COMMITS (For reference only, do not copy!):\n");
        for commit in options.user_commits {
            user.push_str(&format!("- {commit}\n"));
        }
        user.push_str("</user-commits>\n");
    }

    if !options.repo_commits.is_empty() {
        user.push_str("<recent-commits>\n");
        user.push_str("# RECENT REPOSITORY COMMITS (For reference only, do not copy!):\n");
        for commit in options.repo_commits {
            user.push_str(&format!("- {commit}\n"));
        }
        user.push_str("</recent-commits>\n");
    }

    user.push_str("<changes>\n");
    let mut context_budget = options.max_context_chars;
    for file in options.context_files {
        if context_budget == 0 {
            break;
        }
        let Some(block) = render_context(file, context_budget) else {
            break;
        };
        context_budget -= block.chars().count();
        user.push_str(&block);
    }

    user.push_str("<code-changes>\n# CODE CHANGES:\n```diff\n");
    user.push_str(options.diff.trim_end());
    user.push_str("\n```\n</code-changes>\n</changes>\n");

    user.push_str("<reminder>\n");
    user.push_str("Now generate a commit message that describes the CODE CHANGES.\n");
    user.push_str(
        "DO NOT COPY commits from RECENT COMMITS, but use it as reference for the commit style.\n",
    );
    user.push_str("ONLY return a single markdown code block, NO OTHER PROSE!\n");

    user.push_str("</reminder>\n");

    let mut instructions: Vec<&str> = options.instructions.iter().map(String::as_str).collect();
    if options.conventional {
        instructions.push(CONVENTIONAL_INSTRUCTION);
    }

    if !instructions.is_empty() {
        user.push_str("<custom-instructions>\n");
        user.push_str("When generating the commit message, please use the following custom instructions provided by the user.\n");
        for instruction in instructions {
            user.push_str(&format!("- {instruction}\n"));
        }
        user.push_str("</custom-instructions>\n");
    }

    Prompt {
        system: SYSTEM.to_string(),
        user,
    }
}

fn render_context(file: &ContextFile, budget: usize) -> Option<String> {
    const CLOSING: &str = "</original-code>\n";
    const MARKER: &str = "... [context truncated]\n";
    let mut block = format!("<original-code>\n# ORIGINAL CODE:\n// {}\n", file.path);
    let mut available = budget.checked_sub(block.chars().count() + CLOSING.len())?;

    let lines: Vec<_> = file.content.split('\n').collect();
    let width = lines.len().to_string().len();
    // Each numbered line adds its padded number, ": " and a newline.
    let full_size = file.content.chars().count() + 1 + lines.len() * (width + 2);
    let truncated = full_size > available;
    if truncated {
        available = available.checked_sub(MARKER.len())?;
    }
    for (index, line) in lines.iter().enumerate() {
        let size = width + 3 + line.chars().count();
        if size > available {
            break;
        }
        block.push_str(&format!("{:>width$}: {line}\n", index + 1));
        available -= size;
    }
    if truncated {
        block.push_str(MARKER);
    }
    block.push_str(CLOSING);
    Some(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_options<'a>(
        repo_commits: &'a [String],
        user_commits: &'a [String],
        context_files: &'a [ContextFile],
        instructions: &'a [String],
        conventional: bool,
    ) -> PromptOptions<'a> {
        PromptOptions {
            repo_name: "demo",
            branch: "main",
            repo_commits,
            user_commits,
            diff: "diff --git a/a.txt b/a.txt\n-old\n+new\n",
            context_files,
            instructions,
            conventional,
            max_context_chars: 10_000,
        }
    }

    #[test]
    fn includes_repository_commits_and_diff() {
        let repo_commits = vec!["feat: add thing".to_string()];
        let user_commits = vec!["fix: repair thing".to_string()];
        let options = sample_options(&repo_commits, &user_commits, &[], &[], false);
        let prompt = build(&options);

        assert!(prompt.system.contains("think step-by-step"));
        assert!(prompt.user.contains("Repository name: demo"));
        assert!(prompt.user.contains("Branch name: main"));
        assert!(prompt.user.contains("- feat: add thing"));
        assert!(prompt.user.contains("- fix: repair thing"));
        assert!(prompt.user.contains("+new"));
        assert!(!prompt.user.contains("<custom-instructions>"));
    }

    #[test]
    fn skips_empty_commit_lists() {
        let options = sample_options(&[], &[], &[], &[], false);
        let prompt = build(&options);

        assert!(!prompt.user.contains("<user-commits>"));
        assert!(!prompt.user.contains("<recent-commits>"));
    }

    #[test]
    fn renders_context_with_line_numbers() {
        let context = vec![ContextFile {
            path: "src/lib.rs".to_string(),
            content: "fn main() {}\n".to_string(),
        }];
        let options = sample_options(&[], &[], &context, &[], false);
        let prompt = build(&options);

        assert!(prompt.user.contains("# ORIGINAL CODE:"));
        assert!(prompt.user.contains("// src/lib.rs"));
        assert!(prompt.user.contains("1: fn main() {}"));
    }

    #[test]
    fn adds_conventional_and_custom_instructions() {
        let instructions = vec!["Use imperative mood".to_string()];
        let options = sample_options(&[], &[], &[], &instructions, true);
        let prompt = build(&options);

        assert!(prompt.user.contains("<custom-instructions>"));
        assert!(prompt.user.contains("- Use imperative mood"));
        assert!(prompt.user.contains("Conventional Commits"));
    }

    #[test]
    fn truncates_context_to_budget() {
        let content = "line\n".repeat(100);
        let context = vec![ContextFile {
            path: "big.txt".to_string(),
            content,
        }];
        let mut options = sample_options(&[], &[], &context, &[], false);
        options.max_context_chars = 110;
        let prompt = build(&options);

        assert!(prompt.user.contains("... [context truncated]"));
        for limit in 0..=110 {
            options.max_context_chars = limit;
            let prompt = build(&options);
            let (_, changes) = prompt.user.split_once("<changes>\n").unwrap();
            let (blocks, _) = changes.split_once("<code-changes>").unwrap();
            assert!(blocks.chars().count() <= limit);
            assert!(blocks.is_empty() || blocks.ends_with("</original-code>\n"));
        }
    }
}
