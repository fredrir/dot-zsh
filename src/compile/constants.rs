use crate::syntax::quote;

#[derive(Default)]
pub(crate) struct Constants {
    values: Vec<String>,
}

impl Constants {
    pub(crate) fn name(&mut self, value: String) -> String {
        let index = match self.values.iter().position(|existing| *existing == value) {
            Some(index) => index,
            None => {
                self.values.push(value);
                self.values.len() - 1
            }
        };
        format!("__dz{}", index + 1)
    }

    pub(crate) fn declarations(&self) -> String {
        self.values
            .iter()
            .enumerate()
            .map(|(index, value)| format!("typeset -g __dz{}={}\n", index + 1, quote::ansi(value)))
            .collect()
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.values.truncate(len);
    }

    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }
}
