use std::path::Path;

use crate::eval::alias;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Root,
    Plain,
    Function,
    Startup,
}

impl Mode {
    pub(super) fn file_scoped(self) -> bool {
        matches!(self, Mode::Plain | Mode::Startup)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Origin<'a> {
    File(&'a str),
    Fixed(&'a str),
}

#[derive(Clone, Copy)]
pub(super) struct Cx<'a> {
    pub mode: Mode,
    pub origin: Option<&'a Path>,
    pub analysis: bool,
    pub source: Option<Origin<'a>>,
    pub line: usize,
    pub parse: &'a alias::Table,
    pub scope: Scope<'a>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Scope<'a> {
    pub files: Option<&'a OpenFile<'a>>,
    pub loops: usize,
    pub script_loops: usize,
    pub dead: bool,
    pub deferral_suspended: bool,
    pub startup: bool,
    pub reach: Reach,
}

// whether every path runs the code, and whether its input and output are the shell's own
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reach {
    #[default]
    Always,
    Sometimes,
    Redirected,
}

#[derive(Clone, Copy)]
pub(super) struct OpenFile<'a> {
    path: &'a Path,
    outer: Option<&'a OpenFile<'a>>,
}

impl<'a> Cx<'a> {
    pub(super) fn top(parse: &'a alias::Table) -> Self {
        Self {
            mode: Mode::Root,
            origin: None,
            analysis: false,
            source: None,
            line: 0,
            parse,
            scope: Scope::default(),
        }
    }

    pub(super) fn at_line(&self, line: usize) -> Self {
        Self { line, ..*self }
    }

    pub(super) fn parsed_with<'b>(&self, parse: &'b alias::Table) -> Cx<'b>
    where
        'a: 'b,
    {
        Cx { parse, ..*self }
    }

    pub(super) fn start_script(&self) -> Self {
        let scope = Scope {
            script_loops: 0,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn in_loop(&self) -> Self {
        let scope = Scope {
            loops: self.scope.loops + 1,
            script_loops: self.scope.script_loops + 1,
            deferral_suspended: true,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn in_dead_code(&self) -> Self {
        let scope = Scope {
            dead: true,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn on_some_paths(&self) -> Self {
        let reach = match self.scope.reach {
            Reach::Redirected => Reach::Redirected,
            Reach::Always | Reach::Sometimes => Reach::Sometimes,
        };
        let scope = Scope {
            reach,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn redirected(&self) -> Self {
        let scope = Scope {
            reach: Reach::Redirected,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn suspend_deferral(&self) -> Self {
        let scope = Scope {
            deferral_suspended: true,
            ..self.scope
        };
        Self { scope, ..*self }
    }

    pub(super) fn open_file<'b>(&'b self, path: &'b Path) -> OpenFile<'b> {
        OpenFile {
            path,
            outer: self.scope.files,
        }
    }

    pub(super) fn in_file<'b>(&self, file: &'b OpenFile<'b>) -> Cx<'b>
    where
        'a: 'b,
    {
        let scope = Scope {
            files: Some(file),
            ..self.scope
        };
        Cx { scope, ..*self }
    }

    pub(super) fn opened(&self, path: &Path) -> usize {
        self.files().filter(|file| file.path == path).count()
    }

    pub(super) fn open_files(&self) -> usize {
        self.files().count()
    }

    fn files(&self) -> impl Iterator<Item = &OpenFile<'a>> {
        std::iter::successors(self.scope.files, |file| file.outer)
    }

    pub(super) fn eliminates(&self) -> bool {
        !self.analysis && self.scope.loops == 0
    }

    pub(super) fn location(&self) -> Option<String> {
        match self.source? {
            Origin::File(file) => Some(format!("{file}:{}", self.line)),
            Origin::Fixed(location) => Some(location.to_string()),
        }
    }
}
