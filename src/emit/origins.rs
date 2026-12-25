use std::path::Path;

use crate::diag::{Action, IoContext, Result};

pub(crate) fn origins(origins: &std::collections::BTreeMap<String, String>) -> String {
    origins
        .iter()
        .filter(|(name, location)| !format!("{name}{location}").contains(['\t', '\n']))
        .map(|(name, location)| format!("{name}\t{location}\n"))
        .collect()
}

pub(crate) fn read_origins(path: &Path) -> Result<std::collections::BTreeMap<String, String>> {
    let text = crate::exec::observe::read_to_string(path).context(Action::Read, path)?;
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, location)| (name.to_string(), location.to_string()))
        .collect())
}
