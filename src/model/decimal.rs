use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum DecimalParseErr {
    #[error("cannot be empty")]
    Empty,
    #[error("not a valid number")]
    NotANumber,
    #[error("at most two decimal places")]
    TooManyDecimals,
    #[error("cannot be negative")]
    Negative,
    #[error("value is out of range")]
    OutOfRange,
}

pub(super) fn validate_price_input(input: &str) -> Result<(), DecimalParseErr> {
    if input.is_empty() {
        return Err(DecimalParseErr::Empty);
    }

    if input.starts_with('-') {
        return Err(DecimalParseErr::Negative);
    }
    Ok(())
}

pub(super) fn parse_decimal_input(input: &str) -> Result<(&str, Option<&str>), DecimalParseErr> {
    let (whole_str, maybe_frac_str) = match input.split_once('.') {
        Some((whole_str, fraction_str)) => {
            if fraction_str.contains('.') {
                return Err(DecimalParseErr::NotANumber);
            }
            (whole_str, Some(fraction_str))
        }
        None => (input, None),
    };

    if whole_str.is_empty() && maybe_frac_str.is_none_or(str::is_empty) {
        return Err(DecimalParseErr::NotANumber);
    }

    Ok((whole_str, maybe_frac_str))
}

pub(super) fn validate_whole_part_str(whole_str: &str) -> Result<u64, DecimalParseErr> {
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DecimalParseErr::NotANumber);
    }

    if whole_str.is_empty() {
        Ok(0)
    } else {
        let whole = whole_str.parse().map_err(|_| DecimalParseErr::OutOfRange)?;
        Ok(whole)
    }
}

pub(super) fn validate_fract_part_str(fract_str: Option<&str>) -> Result<u64, DecimalParseErr> {
    match fract_str {
        None | Some("") => Ok(0),
        Some(f) if f.len() > 2 => Err(DecimalParseErr::TooManyDecimals),
        Some(f) if !f.bytes().all(|b| b.is_ascii_digit()) => Err(DecimalParseErr::NotANumber),
        Some(f) => {
            let n: u64 = f.parse().map_err(|_| DecimalParseErr::NotANumber)?;
            if f.len() == 1 { Ok(n * 10) } else { Ok(n) }
        }
    }
}
