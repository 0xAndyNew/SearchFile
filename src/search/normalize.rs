use unicode_normalization::UnicodeNormalization;

use crate::model::SearchFilter;

/// Lowercase and strip Vietnamese/Latin diacritics so `bao cao` matches `Báo cáo ĐẶC BIỆT`.
pub fn fold_vietnamese(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.nfd() {
        match ch {
            'đ' | 'Đ' => out.push('d'),
            '\u{0300}'..='\u{036F}' => {} // combining diacritical marks
            c => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQuery {
    pub filter: Option<SearchFilter>,
    pub force_web: bool,
    pub text: String,
    pub folded: String,
}

pub fn parse_query(raw: &str) -> ParsedQuery {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();

    let (filter, force_web, rest) = if let Some(r) = strip_prefix_ci(trimmed, &lower, "f:") {
        (Some(SearchFilter::Files), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "in:") {
        (Some(SearchFilter::Content), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "app:") {
        (Some(SearchFilter::Apps), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "bm:") {
        (Some(SearchFilter::Bookmarks), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "cb:") {
        (Some(SearchFilter::Clipboard), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "sys:") {
        (Some(SearchFilter::System), false, r)
    } else if let Some(r) = trimmed.strip_prefix('>') {
        (Some(SearchFilter::System), false, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "g:") {
        (None, true, r)
    } else if let Some(r) = strip_prefix_ci(trimmed, &lower, "g ") {
        (None, true, r)
    } else {
        (None, false, trimmed)
    };

    let text = rest.trim().to_string();
    let folded = fold_vietnamese(&text);
    ParsedQuery {
        filter,
        force_web,
        text,
        folded,
    }
}

fn strip_prefix_ci<'a>(orig: &'a str, lower_ascii: &str, prefix: &str) -> Option<&'a str> {
    if lower_ascii.starts_with(prefix) {
        Some(&orig[prefix.len()..])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vietnamese_folding() {
        assert_eq!(fold_vietnamese("Báo cáo ĐẶC BIỆT"), "bao cao dac biet");
        assert_eq!(fold_vietnamese("Khóa máy tính"), "khoa may tinh");
        assert_eq!(fold_vietnamese("đường dẫn TỆP"), "duong dan tep");
        assert_eq!(fold_vietnamese("Tiếng Việt 123"), "tieng viet 123");
    }

    #[test]
    fn prefix_parsing() {
        let p = parse_query("in: báo cáo tài chính");
        assert_eq!(p.filter, Some(SearchFilter::Content));
        assert_eq!(p.text, "báo cáo tài chính");
        assert_eq!(p.folded, "bao cao tai chinh");

        let p = parse_query("> khóa máy");
        assert_eq!(p.filter, Some(SearchFilter::System));
        assert_eq!(p.text, "khóa máy");

        let p = parse_query("F: Cargo.toml");
        assert_eq!(p.filter, Some(SearchFilter::Files));
        assert_eq!(p.text, "Cargo.toml");

        let p = parse_query("cb:");
        assert_eq!(p.filter, Some(SearchFilter::Clipboard));
        assert_eq!(p.text, "");

        let p = parse_query("g: rust spotlight");
        assert!(p.force_web);
        assert_eq!(p.text, "rust spotlight");
    }
}
