use std::error;

pub(crate) fn trim_required<T: error::Error>(raw: String, err: T) -> Result<String, T> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        return Err(err);
    }

    if trimmed.len() == raw.len() {
        Ok(raw)
    } else {
        Ok(trimmed.to_string())
    }
}

pub(crate) fn trim_optional<T: error::Error>(
    raw: Option<String>,
    err: T,
) -> Result<Option<String>, T> {
    raw.map(|s| trim_required(s, err)).transpose()
}
