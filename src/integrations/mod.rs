pub(crate) mod autosuggest;
pub(crate) mod compinit;
pub mod path_helper;
pub(crate) mod substitutes;

use std::path::Path;

fn program(argv: &[String]) -> Option<&str> {
    argv.first()
        .and_then(|program| Path::new(program).file_name())
        .and_then(|name| name.to_str())
}
