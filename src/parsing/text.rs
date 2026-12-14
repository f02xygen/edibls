/// Normalizes text for search matching (`ё` -> `е`, lowercase, alphanumeric words separated by spaces).
pub fn normalize_search_text(s: &str) -> String {
    let mapped: String = s
        .to_lowercase()
        .chars()
        .map(|c| {
            if c == 'ё' {
                'е'
            } else if c.is_alphanumeric() {
                c
            } else {
                ' '
            }
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Splits normalized text into lowercase search tokens.
pub fn search_tokens(s: &str) -> Vec<String> {
    normalize_search_text(s)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Truncates a string to at most `max_chars` Unicode scalar values, appending `…` if truncated.
pub fn truncate_with_ellipsis(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() > max_chars {
        let prefix: String = s.chars().take(max_chars - 1).collect();
        format!("{prefix}…")
    } else {
        s.to_string()
    }
}

/// Formats seconds as `m:ss` (e.g. `3:05`).
pub fn format_duration_mmss(total_secs: u64) -> String {
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_tokenize() {
        assert_eq!(normalize_search_text("Ёлка — Прованс!"), "елка прованс");
        assert_eq!(
            search_tokens("Кино - Кукушка (Live)"),
            vec!["кино", "кукушка", "live"]
        );
    }

    #[test]
    fn test_truncate_with_ellipsis() {
        assert_eq!(truncate_with_ellipsis("short", 10), "short");
        assert_eq!(truncate_with_ellipsis("abcdef", 4), "abc…");
    }

    #[test]
    fn test_format_duration_mmss() {
        assert_eq!(format_duration_mmss(0), "0:00");
        assert_eq!(format_duration_mmss(185), "3:05");
    }
}
