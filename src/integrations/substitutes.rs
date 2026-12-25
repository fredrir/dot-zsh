use std::time::{SystemTime, UNIX_EPOCH};

use crate::exec::observe;

use super::program;

pub(crate) struct Substitute {
    argv: &'static [&'static str],
    pub helper: &'static str,
    pub expansion: fn(&str) -> String,
    pub matches: fn(&str) -> bool,
}

const SUBSTITUTES: &[Substitute] = &[
    Substitute {
        argv: &["atuin", "uuid"],
        helper: include_str!("../../assets/uuid7.zsh"),
        expansion: |original| {
            format!("${{${{:-$((_dot_zsh_uuid7()))}}:+${{_dot_zsh_uuid:-{original}}}}}")
        },
        matches: |output| is_uuid7(output, observe::now()),
    },
    Substitute {
        argv: &["locale", "LC_CTYPE"],
        helper: include_str!("../../assets/langinfo.zsh"),
        expansion: |original| format!("${{${{langinfo[CODESET]}}:-{original}}}"),
        matches: is_codeset,
    },
];

pub(crate) fn substitutes() -> &'static [Substitute] {
    SUBSTITUTES
}

pub(crate) fn substitute(argv: &[String]) -> Option<&'static Substitute> {
    let name = program(argv)?;
    SUBSTITUTES
        .iter()
        .find(|substitute| substitute.argv[0] == name && substitute.argv[1..] == argv[1..])
}

fn is_codeset(output: &str) -> bool {
    output.strip_suffix('\n').is_some_and(|codeset| {
        !codeset.is_empty()
            && !matches!(codeset, "C" | "POSIX")
            && codeset
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn is_uuid7(output: &str, now: SystemTime) -> bool {
    let Some(id) = output.strip_suffix('\n') else {
        return false;
    };
    let bytes = id.as_bytes();
    if bytes.len() != 32
        || !bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return false;
    }
    let Ok(millis) = u64::from_str_radix(&id[..12], 16) else {
        return false;
    };
    let now = now.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    });
    bytes[12] == b'7'
        && bytes[13] <= b'7'
        && matches!(bytes[16], b'8' | b'9' | b'a' | b'b')
        && millis.abs_diff(now) < 60_000
}

#[cfg(test)]
#[path = "../../tests/unit/integrations/substitutes_tests.rs"]
mod tests;
