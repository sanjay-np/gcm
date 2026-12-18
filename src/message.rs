pub fn is_conventional(message: &str) -> bool {
    let mut lines = message.lines();
    let Some((prefix, description)) = lines.next().and_then(|line| line.split_once(": ")) else {
        return false;
    };
    if description.trim().is_empty() || lines.next().is_some_and(|line| !line.trim().is_empty()) {
        return false;
    }

    let prefix = prefix.strip_suffix('!').unwrap_or(prefix);
    let kind = if let Some((kind, scope)) = prefix.split_once('(') {
        let Some(scope) = scope.strip_suffix(')') else {
            return false;
        };
        if scope.trim().is_empty() || scope.contains(['(', ')']) {
            return false;
        }
        kind
    } else {
        prefix
    };

    // Projects can define their own types beyond feat and fix.
    valid_type(kind)
}

pub fn valid_type(kind: &str) -> bool {
    kind.starts_with(char::is_alphabetic)
        && kind
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

pub fn extract(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(content) = extract_fenced(trimmed) {
        return cleanup(&content);
    }

    cleanup(trimmed)
}

fn extract_fenced(text: &str) -> Option<String> {
    if let Some(content) = extract_named_fence(text, "text") {
        return Some(content);
    }
    extract_empty_fence(text)
}

fn extract_named_fence(text: &str, language: &str) -> Option<String> {
    let needle = format!("```{language}");
    let start = text.find(&needle)?;
    let after = &text[start + needle.len()..];
    let line_end = after.find('\n')?;
    let info = &after[..line_end];
    if !info.trim().is_empty() {
        return None;
    }
    let rest = &after[line_end + 1..];
    let end = rest.find("```")?;
    Some(rest[..end].to_string())
}

fn extract_empty_fence(text: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(relative_start) = text[search_from..].find("```") {
        let start = search_from + relative_start;
        let after = &text[start + 3..];
        let line_end = after.find('\n')?;
        let info = &after[..line_end];
        if info.trim().is_empty() {
            let rest = &after[line_end + 1..];
            let end = rest.find("```")?;
            return Some(rest[..end].to_string());
        }
        search_from = start + 3;
    }
    None
}

fn cleanup(text: &str) -> String {
    text.trim().trim_matches('\n').trim().to_string()
}

pub fn validate(message: &str, cli: &crate::Cli, conventional: bool) -> anyhow::Result<()> {
    use anyhow::bail;
    let message = message.trim();
    if message.is_empty() {
        bail!("empty commit message");
    }
    if message
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        bail!("unexpected control character in commit message");
    }
    if conventional && !is_conventional(message) {
        bail!(
            "invalid Conventional Commit. Expected `type: description` or `type(scope): description` and a blank line before any body"
        );
    }
    let subject = message.lines().next().unwrap();
    let prefix = subject
        .split_once(": ")
        .map_or("", |(p, _)| p)
        .trim_end_matches('!');
    let (kind, scope) = prefix
        .split_once('(')
        .map_or((prefix, None), |(kind, s)| (kind, s.strip_suffix(')')));
    if let Some(expected) = &cli.kind
        && kind != expected
    {
        bail!("expected commit type {expected}");
    }
    if let Some(expected) = &cli.scope
        && scope != Some(expected.as_str())
    {
        bail!("expected commit scope {expected}");
    }
    if cli.short && message.lines().count() > 1 {
        bail!("expected only a subject line");
    }
    if cli.detailed && !message.lines().skip(1).any(|line| !line.trim().is_empty()) {
        bail!("expected a message body");
    }
    Ok(())
}

// Check generated summaries before review. Users can still choose their own
// body when editing, subject to the explicit --short and --detailed flags.
pub fn validate_generated(
    message: &str,
    cli: &crate::Cli,
    conventional: bool,
) -> anyhow::Result<()> {
    validate(message, cli, conventional)?;
    if cli.bulleted_body(conventional) && !has_bullet_body(message.trim()) {
        anyhow::bail!(
            "expected a subject, one blank line, then one or more changes on separate lines starting with `- `"
        );
    }
    Ok(())
}

fn has_bullet_body(message: &str) -> bool {
    let mut lines = message.lines().skip(1);
    if !lines.next().is_some_and(|line| line.trim().is_empty()) {
        return false;
    }
    let mut has_bullet = false;
    let mut footers = false;
    for line in lines {
        if line.trim().is_empty() {
            if !has_bullet {
                return false;
            }
            footers = true;
        } else if footers {
            let Some((name, value)) = line.split_once(": ") else {
                return false;
            };
            if !(name == "BREAKING CHANGE" || valid_type(name)) || value.trim().is_empty() {
                return false;
            }
        } else if line
            .strip_prefix("- ")
            .is_some_and(|text| !text.trim().is_empty())
        {
            has_bullet = true;
        } else {
            return false;
        }
    }
    has_bullet
}

#[cfg(test)]
mod tests {
    use super::{extract, is_conventional};

    #[test]
    fn accepts_conventional_types_scopes_and_breaking_changes() {
        for message in [
            "fix: handle empty inputs",
            "feat(cli): add verbose mode",
            "refactor!: remove legacy API",
            "build(deps-dev)!: update toolchain\n\nBREAKING CHANGE: requires Rust 1.88",
            "custom-type: support project conventions",
        ] {
            assert!(is_conventional(message), "{message}");
        }
    }

    #[test]
    fn rejects_invalid_headers_and_missing_body_separator() {
        for message in [
            "Update dependencies",
            "fix:no space",
            "fix: ",
            ": missing type",
            "fix(): empty scope",
            "fix(cli: missing bracket",
            "feat!!: extra bang",
            "Here is the message: fix: handle errors",
            "fix: subject\nbody",
        ] {
            assert!(!is_conventional(message), "{message}");
        }
    }

    #[test]
    fn generated_summaries_require_bullets_and_allow_footers() {
        use super::validate_generated;
        use crate::Cli;
        use clap::Parser;

        let default = Cli::parse_from(["gcm"]);
        for text in [
            "fix: handle empty input",
            "fix: handle empty input\n\nHandled empty input.",
            "fix: handle empty input\n\nRefs: #42",
            "fix: handle empty input\n\n- Added a check.\nExtra prose.",
            "fix: handle empty input\n\n- ",
        ] {
            assert!(validate_generated(text, &default, true).is_err(), "{text}");
        }
        let summary = "fix(cli): handle empty input\n\n- Added a check.\n- Covered empty input in tests.\n\nRefs: #42";
        validate_generated(summary, &default, true).unwrap();
        let short = Cli::parse_from(["gcm", "--short"]);
        validate_generated("fix: handle empty input", &short, true).unwrap();
        assert!(validate_generated(summary, &short, true).is_err());
        validate_generated("Handle empty input", &default, false).unwrap();
    }

    #[test]
    fn plain_message_is_returned_as_is() {
        assert_eq!(extract("feat: add thing"), "feat: add thing");
    }

    #[test]
    fn extracts_text_block() {
        assert_eq!(extract("```text\nfeat: add thing\n```"), "feat: add thing");
    }

    #[test]
    fn extracts_text_block_surrounded_by_prose() {
        assert_eq!(
            extract("Here is the message:\n```text\nfeat: add thing\n```\nDone."),
            "feat: add thing"
        );
    }

    #[test]
    fn extracts_empty_language_fence() {
        assert_eq!(extract("```\nfeat: add thing\n```"), "feat: add thing");
    }

    #[test]
    fn does_not_treat_diff_fence_as_message() {
        let raw = "```diff\n+hello\n```";
        assert_eq!(extract(raw), raw);
    }

    #[test]
    fn handles_whitespace_only() {
        assert_eq!(extract("  \n\t"), "");
    }

    #[test]
    fn trims_blank_lines_inside_fence() {
        assert_eq!(
            extract("```text\n\nfeat: add thing\n\n```"),
            "feat: add thing"
        );
    }
}
