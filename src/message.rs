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

#[cfg(test)]
mod tests {
    use super::extract;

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
