use rusqlite::ToSql;

pub(super) fn push_param(params: &mut Vec<Box<dyn ToSql>>, value: impl ToSql + 'static) -> usize {
    params.push(Box::new(value));
    params.len()
}

pub(super) fn like_contains_patterns(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|token| {
            let mut pattern = String::with_capacity(token.len() + 2);
            pattern.push('%');
            for ch in token.chars() {
                if matches!(ch, '\\' | '%' | '_') {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
            pattern.push('%');
            pattern
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns_split_escape_and_trim() {
        assert_eq!(like_contains_patterns(""), Vec::<String>::new());
        assert_eq!(like_contains_patterns("   \t\n "), Vec::<String>::new());
        assert_eq!(
            like_contains_patterns("  Biogesic   500 "),
            vec!["%Biogesic%".to_owned(), "%500%".to_owned()]
        );
        assert_eq!(
            like_contains_patterns(r"50% off_item\test"),
            vec![r"%50\%%".to_owned(), r"%off\_item\\test%".to_owned()]
        );
    }
}
