pub(crate) fn word(value: &str) -> String {
    if !value.is_empty() && value.bytes().all(is_plain) && !value.starts_with(['~', '=']) {
        return value.to_string();
    }
    if value.chars().any(char::is_control) {
        return ansi(value);
    }
    format!("'{}'", value.replace('\'', r"'\''"))
}

pub(crate) fn ansi(value: &str) -> String {
    let mut out = String::from("$'");
    for character in value.chars() {
        match character {
            '\\' => out.push_str(r"\\"),
            '\'' => out.push_str(r"\'"),
            '\n' => out.push_str(r"\n"),
            '\t' => out.push_str(r"\t"),
            '\r' => out.push_str(r"\r"),
            c if c.is_control() => out.push_str(&format!(r"\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub(crate) fn unquoted(word: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = word.chars();
    while let Some(character) = chars.next() {
        match character {
            '\\' => out.push(chars.next()?),
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    inner => out.push(inner),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' | '$' | '`' => return None,
                    inner => out.push(inner),
                }
            },
            '$' | '`' => return None,
            other => out.push(other),
        }
    }
    Some(out)
}

// a single-quoted string closed right before another opens: `rc_quotes` reads the pair as a quote
pub(crate) fn rc_quoted(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    let mut double = false;
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                chars.next();
            }
            '"' => double = !double,
            '\'' if !double => loop {
                match chars.next() {
                    None => return false,
                    Some('\'') if chars.peek() == Some(&'\'') => return true,
                    Some('\'') => break,
                    Some(_) => {}
                }
            },
            _ => {}
        }
    }
    false
}

pub(crate) fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'+' | b'@' | b',' | b':')
}

pub(crate) fn is_plain_path(value: &str) -> bool {
    value.starts_with('/') && value.bytes().all(is_plain)
}

/// An expansion that gives `value`, to stand where an expansion stood: alone
/// or inside another, in quotes or out of them. `value` is plain: zsh 5.9
/// keeps its own token for `-` and other characters when an unquoted word in
/// `${:-word}` goes through `:A` or `:P`, so the word is quoted.
pub(crate) fn held(value: &str) -> String {
    match value.bytes().all(|byte| byte.is_ascii_digit()) {
        true => format!("${{:-{value}}}"),
        false => format!("${{:-\"{value}\"}}"),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/quote_tests.rs"]
mod tests;
