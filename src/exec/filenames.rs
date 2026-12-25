//! The words zsh makes of a pattern that names files, asked of zsh and kept.
//!
//! Which names a pattern matches, how each word is spelled and the order the
//! words come in are zsh's to say, and the order is the locale's. So the
//! build asks zsh, once for a pattern and the names it could match, and takes
//! the answer only where it is the same in whatever locale the shell starts:
//! when every locale the system lists gives the same words in the same
//! order, or when the compiled code leaves one locale known.
//!
//! The directories a pattern can read are listed here first. Each listing is
//! an input the build records, and what was listed is part of what the
//! answer is kept under. A listing holds every name its part of the pattern
//! could match, with a wildcard read as anything at all, so it can only hold
//! more than zsh matches; an answer that names a file no listing holds is
//! not taken.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;

use super::cache::{self, Cache, Key, Outcome};
use super::env::Vars;
use super::observe;
use super::probe::TIMEOUT;
use crate::diag::Result;
use crate::syntax::{quote, script};

const NAME: &str = "filenames";

// the directories a pattern may make the build list before it is left to zsh
const MOST: usize = 2048;

// a zsh is not started for fewer locales than this while another could take them
const FEWEST: usize = 16;

// where a system keeps the locales it lists
const STORES: [&str; 3] = [
    "/usr/share/locale",
    "/usr/lib/locale",
    "/usr/lib/locale/locale-archive",
];

// `$1`: the word; `$2`, `$3`: the locale it is matched and sorted under; the
// rest: locales that are to sort it the same, or the script ends with status 3.
// A locale that puts no two neighbouring words in an order has none for them:
// under it zsh leaves the words as the file system and its sort happen to.
const SCRIPT: &str = r#"unset LC_ALL LANG
LC_COLLATE=C LC_CTYPE=C
LC_CTYPE=$2 LC_COLLATE=$3
eval "first=( $1 )" || exit
word=$1
shift 3
for locale; do
  LC_COLLATE=C
  LC_COLLATE=$locale
  eval "words=( $word )" || exit
  [[ "${(pj:\0:)words}" == "${(pj:\0:)first}" ]] && continue
  for (( at = 1; at < $#first; at++ )); do
    pair=( "$first[at]" "$first[at+1]" ) back=( "$first[at+1]" "$first[at]" )
    pair=( "${(@o)pair}" ) back=( "${(@o)back}" )
    [[ "${(pj:\0:)pair}" == "${(pj:\0:)back}" ]] && exit 3
  done
done
for name in "${first[@]}"; do print -rn -- "$name"$'\0'; done"#;

/// One piece of a pattern, between two slashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Text that stands for itself.
    Text(String),
    /// `*`, `?` or a bracketed class, as zsh is to read it.
    Wild(String),
}

/// The locale the shell matches and sorts under, where the build knows it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Locale {
    pub collate: String,
    pub ctype: String,
}

#[derive(Clone)]
struct Asking {
    zsh: PathBuf,
    env: Vars,
    search: Vec<PathBuf>,
    cache: Cache,
    left: Rc<RefCell<BTreeSet<String>>>,
    // what each pattern gave when it was first met: a compile reads one
    // answer however often it meets the pattern
    answered: Rc<RefCell<Answered>>,
}

type Answered = BTreeMap<(String, Option<Locale>), Option<Vec<String>>>;

thread_local! {
    static ASKING: RefCell<Option<Asking>> = const { RefCell::new(None) };
}

/// Ends, when dropped, what `asking` began.
pub(crate) struct Asked {
    before: Option<Asking>,
    left: Rc<RefCell<BTreeSet<String>>>,
}

impl Asked {
    /// The patterns left to zsh since `asking` because the locales the
    /// system lists do not put their files in one order.
    pub(crate) fn left(&self) -> Vec<String> {
        self.left.borrow().iter().cloned().collect()
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        ASKING.set(self.before.take());
    }
}

/// Until the value returned is dropped, patterns met on this thread are
/// asked of `zsh`, given `env`, and the answers kept in `cache`; `locale`
/// is looked for in `search`. Elsewhere a pattern is left to zsh.
pub(crate) fn asking(zsh: &Path, env: Vars, search: &[PathBuf], cache: &Cache) -> Asked {
    let left = Rc::default();
    let asking = Asking {
        zsh: zsh.to_path_buf(),
        env,
        search: search.to_vec(),
        cache: cache.clone(),
        left: Rc::clone(&left),
        answered: Rc::default(),
    };
    let before = ASKING.replace(Some(asking));
    Asked { before, left }
}

#[cfg(not(test))]
fn unasked() -> Option<Asking> {
    None
}

// a unit test has no build around it: zsh is found as a build finds it, and nothing is kept
#[cfg(test)]
fn unasked() -> Option<Asking> {
    let environment = crate::build::Environment::capture();
    Some(Asking {
        zsh: crate::verify::shell_path(&environment).ok()?,
        env: environment.inherited().zsh(),
        search: environment.path(),
        cache: Cache::default(),
        left: Rc::default(),
        answered: Rc::default(),
    })
}

/// The words zsh makes of the pattern whose parts between slashes are
/// `parts`, the first of them what stands before the leading slash, and none
/// when nothing matches. `None` when the build does not ask, zsh does not
/// answer, or the answer is not the same in every locale the shell may
/// start in.
pub(crate) fn generated(parts: &[Vec<Piece>], locale: Option<&Locale>) -> Option<Vec<String>> {
    let asking = ASKING.with_borrow(Clone::clone).or_else(unasked)?;
    let asked = (source(parts), locale.cloned());
    if let Some(answer) = asking.answered.borrow().get(&asked) {
        return answer.clone();
    }
    let answer = answer(asking.clone(), parts, locale);
    asking.answered.borrow_mut().insert(asked, answer.clone());
    answer
}

fn answer(
    mut asking: Asking,
    parts: &[Vec<Piece>],
    locale: Option<&Locale>,
) -> Option<Vec<String>> {
    let listed = Listed::of(parts)?;
    let orders = match locale {
        Some(locale) => Orders::One(locale.clone()),
        None if listed.plain => Orders::Every(asking.locales()?),
        None => return None,
    };
    let source = source(parts);
    let identity = [
        NAME.to_string(),
        source.clone(),
        listed.digest(),
        orders.name(),
    ];
    let key = Key::new(&identity, &asking.zsh, &asking.env);
    let (zsh, env) = (asking.zsh.clone(), asking.env.clone());
    let answer = asking
        .cache
        .get_or_run(key, || ask(&zsh, &env, &source, &orders))
        .ok()?;
    if answer.as_ref().is_err_and(|failure| failure == DIFFERS) {
        asking.left.borrow_mut().insert(source);
    }
    let printed = answer.ok()?;
    let words: Vec<String> = printed.split_terminator('\0').map(str::to_string).collect();
    listed.holds(parts, &words).then_some(words)
}

enum Orders {
    One(Locale),
    Every(Vec<String>),
}

impl Orders {
    fn name(&self) -> String {
        match self {
            Orders::One(locale) => format!("{} {}", locale.collate, locale.ctype),
            Orders::Every(locales) => format!("{:016x}", script::hash(&locales.join("\n"))),
        }
    }
}

impl Asking {
    // the locales the system lists, `C` among them
    fn locales(&mut self) -> Option<Vec<String>> {
        let candidates = self.search.iter().map(|dir| dir.join("locale"));
        let program = candidates
            .into_iter()
            .find(|path| observe::is_executable(path))?;
        let stores = STORES.map(|store| format!("{:?}", observe::metadata(Path::new(store)).ok()));
        let argv = ["locale".to_string(), "-a".to_string()];
        let identity: Vec<String> = argv.iter().cloned().chain(stores).collect();
        let key = Key::new(&identity, &program, &self.env);
        let env = self.env.clone();
        let listed = self
            .cache
            .get_or_run(key, || cache::run(&argv, &program, &env, TIMEOUT))
            .ok()?
            .ok()?;
        let named: BTreeSet<&str> = listed.lines().filter(|line| !line.is_empty()).collect();
        let c = ["C".to_string()];
        let rest = named.into_iter().filter(|name| *name != "C");
        Some(c.into_iter().chain(rest.map(str::to_string)).collect())
    }
}

// the pattern as zsh source: what stands for itself quoted, and `(N)` so that no match is no error
fn source(parts: &[Vec<Piece>]) -> String {
    let piece = |piece: &Piece| match piece {
        Piece::Text(text) if text.is_empty() => String::new(),
        Piece::Text(text) => quote::word(text),
        Piece::Wild(wild) => wild.clone(),
    };
    let part = |part: &Vec<Piece>| part.iter().map(piece).collect::<String>();
    let word = parts.iter().map(part).collect::<Vec<_>>().join("/");
    format!("{word}(N)")
}

fn ask(zsh: &Path, env: &Vars, source: &str, orders: &Orders) -> Result<Outcome> {
    let run = |ctype: &str, collate: &str, locales: &[String]| {
        let program = zsh.to_string_lossy().into_owned();
        let head = [
            program.as_str(),
            "-fc",
            SCRIPT,
            "zsh",
            source,
            ctype,
            collate,
        ];
        let locales = locales.iter().map(String::as_str);
        let argv: Vec<String> = head
            .into_iter()
            .chain(locales)
            .map(str::to_string)
            .collect();
        cache::run(&argv, zsh, env, TIMEOUT)
    };
    let (first, locales) = match orders {
        Orders::One(locale) => return run(&locale.ctype, &locale.collate, &[]),
        Orders::Every(locales) => (run("C", "C", &[])?, locales),
    };
    let several = |words: &String| words.matches('\0').count() > 1;
    if !first.as_ref().is_ok_and(several) {
        return Ok(first);
    }
    let processors = thread::available_parallelism().map_or(1, NonZero::get);
    let most = locales.len().div_ceil(processors).max(FEWEST);
    let answers: Vec<Result<Outcome>> = thread::scope(|scope| {
        let asked: Vec<_> = locales
            .chunks(most)
            .map(|some| scope.spawn(|| observe::aside(|| run("C", "C", some))))
            .collect();
        let joined = asked.into_iter().map(thread::ScopedJoinHandle::join);
        joined
            .map(|answer| answer.unwrap_or_else(|_| Ok(Err(STOPPED.to_string()))))
            .collect()
    });
    for answer in answers {
        if answer? != first {
            return Ok(Err(DIFFERS.to_string()));
        }
    }
    Ok(first)
}

const DIFFERS: &str = "the words or their order differ with the locale";

const STOPPED: &str = "zsh was not asked";

/// What the build listed for a pattern.
struct Listed {
    seen: String,
    names: BTreeMap<String, BTreeSet<String>>,
    plain: bool,
}

impl Listed {
    fn of(parts: &[Vec<Piece>]) -> Option<Self> {
        let mut listed = Self {
            seen: String::new(),
            names: BTreeMap::new(),
            plain: true,
        };
        let (before, parts) = parts.split_first()?;
        if !before.is_empty() {
            return None;
        }
        let mut words = vec![String::new()];
        for (at, part) in parts.iter().enumerate() {
            match text(part) {
                Some(text) => {
                    listed.plain &= text.is_ascii();
                    for word in &mut words {
                        *word = format!("{word}/{text}");
                    }
                }
                None => words = listed.matched(&words, part, at + 1 == parts.len())?,
            }
        }
        if parts.last().is_some_and(|last| text(last).is_some()) {
            for word in &words {
                listed.named(word);
            }
        }
        Some(listed)
    }

    // the words so far, each with every name listed for the part after it
    fn matched(&mut self, words: &[String], part: &[Piece], last: bool) -> Option<Vec<String>> {
        let any = superset(part);
        let mut matched = Vec::new();
        for word in words {
            let dir = format!("{word}/");
            for name in self.list(&dir, &any)? {
                let path = format!("{dir}{name}");
                if last || self.is_dir(&path) {
                    matched.push(path);
                }
            }
            if matched.len() > MOST {
                return None;
            }
        }
        Some(matched)
    }

    fn list(&mut self, dir: &str, any: &str) -> Option<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        self.seen.push_str(&format!("list {dir}\0{any}\0"));
        match observe::read_dir_matching(Path::new(dir), any) {
            Ok(entries) => {
                let mut found = Vec::new();
                for entry in entries {
                    found.push(entry.ok()?.file_name());
                }
                found.sort();
                for name in found {
                    self.seen.push_str(&format!("{}\0", name.to_string_lossy()));
                    match name.into_string() {
                        Ok(name) => {
                            self.plain &= name.is_ascii();
                            names.insert(name);
                        }
                        Err(_) => self.plain = false,
                    }
                }
            }
            Err(error) => self.seen.push_str(&format!("{:?}\0", error.kind())),
        }
        self.seen.push('\n');
        self.names
            .entry(dir.to_string())
            .or_default()
            .extend(names.iter().cloned());
        Some(names)
    }

    fn is_dir(&mut self, path: &str) -> bool {
        let is_dir = observe::is_dir(Path::new(path));
        self.seen.push_str(&format!("dir {path}\0{is_dir}\n"));
        is_dir
    }

    // a word that ends in text is a word of zsh's when the file is there
    fn named(&mut self, word: &str) {
        let path = Path::new(word);
        let (present, exists) = (observe::is_present(path), observe::exists(path));
        self.seen
            .push_str(&format!("file {word}\0{present}{exists}\n"));
    }

    fn digest(&self) -> String {
        format!("{:016x}", script::hash(&self.seen))
    }

    // whether each word is spelled as the pattern is and names only what was listed
    fn holds(&self, parts: &[Vec<Piece>], words: &[String]) -> bool {
        words.iter().all(|word| {
            let pieces: Vec<&str> = word.split('/').collect();
            pieces.len() == parts.len()
                && parts.iter().enumerate().all(|(at, part)| match text(part) {
                    Some(text) => pieces[at] == text,
                    None => {
                        let dir = format!("{}/", pieces[..at].join("/"));
                        self.names
                            .get(&dir)
                            .is_some_and(|names| names.contains(pieces[at]))
                    }
                })
        })
    }
}

// what a part is when no wildcard is in it
fn text(part: &[Piece]) -> Option<String> {
    let texts = part.iter().map(|piece| match piece {
        Piece::Text(text) => Some(text.as_str()),
        Piece::Wild(_) => None,
    });
    texts
        .collect::<Option<Vec<&str>>>()
        .map(|texts| texts.concat())
}

// a pattern for the names of a listing: every wildcard is read as any text
fn superset(part: &[Piece]) -> String {
    let piece = |piece: &Piece| match piece {
        Piece::Text(text) => glob::Pattern::escape(text),
        Piece::Wild(_) => "*".to_string(),
    };
    part.iter().map(piece).collect()
}

#[cfg(test)]
#[path = "../../tests/unit/exec/filenames_tests.rs"]
mod tests;
