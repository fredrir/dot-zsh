//! Names assigned by arithmetic shucked does not type: math functions, subscript flags, `**=`.

use crate::syntax::tree::Assigned;

const ASSIGN: &[&str] = &[
    "<<=", ">>=", "&&=", "||=", "^^=", "**=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "++",
    "--",
];

pub(super) fn assigned(expr: &str) -> Vec<Assigned> {
    let bytes = expr.as_bytes();
    let name_byte = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let previous = index.checked_sub(1).map(|at| bytes[at]);
        let start = index;
        let expansion = bytes[index] == b'$';
        if expansion {
            index += 1;
            if bytes.get(index) == Some(&b'{') {
                index += expr[index..].find('}').map_or(1, |close| close + 1);
            } else {
                while bytes.get(index).is_some_and(name_byte) {
                    index += 1;
                }
            }
        } else if (bytes[index].is_ascii_alphabetic() || bytes[index] == b'_')
            && !previous.is_some_and(|byte| name_byte(&byte) || matches!(byte, b'#' | b'.'))
        {
            while bytes.get(index).is_some_and(name_byte) {
                index += 1;
            }
            if bytes.get(index) == Some(&b'[') {
                index += expr[index..].find(']').map_or(0, |close| close + 1);
            }
        } else {
            index += 1;
            continue;
        }
        let after = expr[index..].trim_start();
        let before = expr[..start].trim_end();
        let assigns = ASSIGN.iter().any(|operator| after.starts_with(operator))
            || (after.starts_with('=') && !after.starts_with("=="))
            || before.ends_with("++")
            || before.ends_with("--");
        match (assigns, expansion) {
            (true, true) => out.push(Assigned::Dynamic),
            (true, false) => out.push(Assigned::Name(expr[start..index].to_string())),
            _ => {}
        }
    }
    out
}
