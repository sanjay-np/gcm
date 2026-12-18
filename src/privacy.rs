use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;

use crate::worktree;

pub struct Filter {
    project: Gitignore,
    command: Gitignore,
}

impl Filter {
    pub fn load(root: &Path, exclude: &[String]) -> Result<Self> {
        let mut project = GitignoreBuilder::new(root);
        if let Some(mut file) = worktree::open_regular(root, Path::new(".gcmignore"))? {
            let mut rules = String::new();
            file.read_to_string(&mut rules)
                .context("cannot read .gcmignore")?;
            for (i, line) in rules.lines().enumerate() {
                project
                    .add_line(None, line)
                    .with_context(|| format!("invalid .gcmignore line {}", i + 1))?;
            }
        }
        let mut command = GitignoreBuilder::new(root);
        for pattern in exclude {
            command
                .add_line(None, pattern)
                .context("invalid --exclude pattern")?;
        }
        Ok(Self {
            project: project.build()?,
            command: command.build()?,
        })
    }

    pub fn excluded(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        name == ".env"
            || name.starts_with(".env.")
            || matches!(
                name.as_str(),
                ".gcmignore"
                    | ".envrc"
                    | ".git-credentials"
                    | ".npmrc"
                    | ".netrc"
                    | ".pypirc"
                    | "credentials"
                    | "credentials.json"
                    | "secrets.json"
                    | "id_rsa"
                    | "id_dsa"
                    | "id_ecdsa"
                    | "id_ed25519"
                    | "auth.json"
                    | "service-account.json"
            )
            || [".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore"]
                .iter()
                .any(|ext| name.ends_with(ext))
            || self
                .project
                .matched_path_or_any_parents(path, false)
                .is_ignore()
            || self
                .command
                .matched_path_or_any_parents(path, false)
                .is_ignore()
    }
}

// Scan the assembled prompt too. File filtering alone misses commit subjects,
// branch names, instructions and values in context outside the changed lines.
pub fn looks_sensitive(text: &str) -> bool {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix)
        -----BEGIN\ (?:[A-Z0-9]+\ )*PRIVATE\ KEY----- |
        (?:gh[pousr]_|github_pat_|sk-(?:proj-)?|xox[baprs]-)[a-z0-9_-]{16,} |
        eyJ[a-z0-9_-]{8,}\.[a-z0-9_-]{8,}\.[a-z0-9_-]{8,} |
        (?:AKIA|ASIA)[A-Z0-9]{16}\b |
        [a-z]+://[^\s/:]+:[^\s/@]+@ |
        \bbearer\s+[a-z0-9._~-]{16,} |
        \b(?:[a-z0-9]+[_-])*(?:password|passwd|api[_-]?key|access[_-]?key|secret|token)
        ["']?[\x20\t]*(?:
            [:=][\x20\t]*["'][^"'\r\n]{8,}["'] |
            =[\x20\t]*[a-z0-9+/@._~-]{8,} |
            :[\x20\t]*[a-z0-9+/@_~-]{8,}[\x20\t]*(?:[\r\n,;\#]|$)
        )
    "#,
        )
        .expect("valid secret patterns")
    });
    SECRET.is_match(text)
}

pub fn check_prompt(text: &str) -> Result<()> {
    if looks_sensitive(text) {
        bail!(
            "possible secret in prompt. Review instructions, branch name and recent commit subjects before retrying"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignores_type_annotations_but_catches_unquoted_values() {
        assert!(!looks_sensitive("let token: TokenResponse = load();"));
        assert!(!looks_sensitive("static SECRET: LazyLock<Regex> = init();"));
        assert!(looks_sensitive(concat!("token: ", "abc123456789\n")));
    }

    #[test]
    fn detects_common_secret_shapes() {
        for pattern in [
            concat!("-----BEGIN OPENSSH ", "PRIVATE KEY-----"),
            concat!("ghp_", "12345678901234567890"),
            concat!(r#"{"api_key": "#, r#""notarealvalue"}"#),
            concat!("DB_PASSWORD=", "12345678"),
            concat!("postgres://", "user:pass@host"),
        ] {
            assert!(looks_sensitive(pattern), "{pattern}");
        }
        assert!(!looks_sensitive("fix(auth): handle password reset"));
    }
}
