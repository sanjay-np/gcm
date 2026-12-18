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
5. Generate a thoughtful and succinct commit message for the given CODE CHANGES. It MUST follow the established writing conventions.
6. Remove any meta information like issue references, tags, or author names from the commit message. The developer will add them.
7. Now only show your message, wrapped with a single markdown ```text codeblock! Do not provide any explanations or details"#;

const CONVENTIONAL_INSTRUCTION: &str = "Use the Conventional Commits specification for the commit message (for example `feat: ...`, `fix: ...`). Keep the subject concise and under 72 characters. Add a body only when it adds useful context.";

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
        let (block, used) = render_context(file, context_budget);
        context_budget = context_budget.saturating_sub(used);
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
    user.push_str("```text\ncommit message goes here\n```\n");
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

fn render_context(file: &ContextFile, budget: usize) -> (String, usize) {
    let closing = "</original-code>\n";
    let mut block = String::new();
    block.push_str("<original-code>\n");
    block.push_str("# ORIGINAL CODE:\n");
    block.push_str(&format!("// {}\n", file.path));

    let lines: Vec<&str> = file.content.split('\n').collect();
    let width = lines.len().to_string().len();
    let mut used = block.chars().count();
    let mut body = String::new();
    let mut truncated = false;

    for (index, line) in lines.iter().enumerate() {
        let numbered = format!("{:>width$}: {line}\n", index + 1, width = width);
        let numbered_len = numbered.chars().count();
        if used + numbered_len > budget {
            truncated = true;
            break;
        }
        used += numbered_len;
        body.push_str(&numbered);
    }

    if truncated {
        let marker = "... [context truncated]\n";
        body.push_str(marker);
        used += marker.chars().count();
    }

    block.push_str(&body);
    block.push_str(closing);
    used += closing.chars().count();

    (block, used)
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
        options.max_context_chars = 80;
        let prompt = build(&options);

        assert!(prompt.user.contains("... [context truncated]"));
    }
}
