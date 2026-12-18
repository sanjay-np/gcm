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
