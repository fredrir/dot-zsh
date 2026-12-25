//! Every question a build asks of the world outside it, with the answer it
//! got. A build is a function of those answers and of the commands its cache
//! keeps, so while each question still has its answer a build would print the
//! same lines and write nothing. Each is asked again as it was first asked,
//! file contents included: no timestamp stands in for an answer. A record is
//! volatile once the build did something a later build cannot be held to: it
//! read the clock, or ran a command its cache does not keep.
//!
//! The functions here stand in for the ones in `std::fs` that read; clippy
//! turns the direct ones away (`clippy.toml`), so nothing is read unrecorded.
//!
//! A record is one thread's. A thread the build starts beside it says that
//! what it reads is its own (`aside`); a read on a thread that neither
//! records nor said so, while another records, is one no record holds, and
//! the record being made is volatile for it.

#![allow(
    clippy::disallowed_methods,
    reason = "the one place that asks the file system"
)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use glob::Pattern;
use nix::unistd::AccessFlags;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Question {
    Exists(PathBuf),
    Present(PathBuf),
    File(PathBuf),
    Dir(PathBuf),
    Executable(PathBuf),
    Opens(PathBuf),
    Access(PathBuf, i32),
    Stat(PathBuf),
    Lstat(PathBuf),
    Content(PathBuf),
    Head(PathBuf, u64),
    Real(PathBuf),
    Names(PathBuf, String),
    Cwd,
    Variable(String),
    Login,
    Host,
}

/// What `stat` gives for a file: its identity, short of reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sig {
    dev: u64,
    ino: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Sig {
    fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Trace {
    pub seen: BTreeMap<Question, u64>,
    pub volatile: bool,
}

/// The first question that no longer has the answer seen; `told` answers the
/// ones this module cannot ask.
pub(crate) fn changed(
    seen: &[(Question, u64)],
    told: impl Fn(&Question) -> Option<u64>,
) -> Option<&Question> {
    seen.iter()
        .find(|(question, seen)| told(question).or_else(|| answer(question)) != Some(*seen))
        .map(|(question, _)| question)
}

#[derive(Default)]
struct Record {
    trace: Trace,
    aside: usize,
}

thread_local! {
    static RECORD: RefCell<Option<Record>> = const { RefCell::new(None) };
    // how deep a thread that makes no record is in reads it said are its own
    static APART: Cell<usize> = const { Cell::new(0) };
    // the names in each directory a record has listed since anything could
    // last change one: a compile asks for one name of a directory many times
    static LISTED: RefCell<BTreeMap<PathBuf, Rc<Listing>>> = const { RefCell::new(BTreeMap::new()) };
}

// a directory's names as the file system lists them, and for finding one
struct Listing {
    names: Vec<OsString>,
    named: BTreeSet<OsString>,
}

// the records being made, on any thread
static RECORDING: AtomicUsize = AtomicUsize::new(0);

// a thread that neither records nor said its reads are its own read
// something while a record was being made
static STRAYED: AtomicBool = AtomicBool::new(false);

// a record begun inside another takes its questions from it
struct Outer(Option<Record>);

impl Drop for Outer {
    fn drop(&mut self) {
        RECORDING.fetch_sub(1, Ordering::Relaxed);
        RECORD.set(self.0.take());
        volatile();
    }
}

// whether the reads set aside were a record's, or a thread's that makes none
struct Aside(bool);

impl Drop for Aside {
    fn drop(&mut self) {
        match self.0 {
            true => with(|record| record.aside = record.aside.saturating_sub(1)),
            false => APART.set(APART.get().saturating_sub(1)),
        }
        disturbed();
    }
}

/// What was read of directories may no longer hold: the build wrote, or a
/// command it started has run.
pub(crate) fn disturbed() {
    LISTED.with_borrow_mut(BTreeMap::clear);
}

fn with(change: impl FnOnce(&mut Record)) {
    RECORD.with_borrow_mut(|record| match record {
        Some(record) => change(record),
        None => strayed(),
    });
}

// what a record would have held was done where none is made
fn strayed() {
    if APART.get() == 0 && RECORDING.load(Ordering::Relaxed) > 0 {
        STRAYED.store(true, Ordering::Relaxed);
    }
}

/// Runs `run`, and returns with it every question it asked.
pub(crate) fn record<T>(run: impl FnOnce() -> T) -> (T, Trace) {
    let _outer = Outer(RECORD.replace(Some(Record::default())));
    RECORDING.fetch_add(1, Ordering::Relaxed);
    disturbed();
    let value = run();
    disturbed();
    let mut trace = RECORD.take().map(|record| record.trace).unwrap_or_default();
    trace.volatile |= STRAYED.swap(false, Ordering::Relaxed);
    (value, trace)
}

/// Runs `run`, and when it comes back with nothing forgets every question
/// it asked, as if it had not run.
pub(crate) fn attempt<T>(run: impl FnOnce() -> Option<T>) -> Option<T> {
    let before = RECORD.with_borrow(|record| record.as_ref().map(|record| record.trace.clone()));
    let value = run();
    if let (None, Some(before)) = (&value, before) {
        with(|record| record.trace = before);
    }
    value
}

/// Runs `run` unrecorded: what it reads is its own, as a kept command's
/// scratch files are, or is about to be written over. A thread started
/// beside a build runs all it does this way.
pub(crate) fn aside<T>(run: impl FnOnce() -> T) -> T {
    let recorded = RECORD.with_borrow_mut(|record| match record {
        Some(record) => {
            record.aside += 1;
            true
        }
        None => {
            APART.set(APART.get() + 1);
            false
        }
    });
    let _aside = Aside(recorded);
    run()
}

pub(crate) fn volatile() {
    with(|record| record.trace.volatile |= record.aside == 0);
}

/// An answer the caller worked out, as for the environment it captured.
pub(crate) fn told(question: Question, digest: u64) {
    note(|| question, digest);
}

/// `path` now holds `bytes`, written by the build that asked for its content.
pub(crate) fn wrote(path: &Path, bytes: &[u8]) {
    disturbed();
    let digest = content_digest(&Ok(bytes));
    with(|record| {
        record
            .trace
            .seen
            .insert(Question::Content(path.to_path_buf()), digest);
    });
}

fn note(question: impl FnOnce() -> Question, digest: u64) {
    with(|record| {
        if record.aside == 0
            && let Some(earlier) = record.trace.seen.insert(question(), digest)
            && earlier != digest
        {
            record.trace.volatile = true;
        }
    });
}

fn answer(question: &Question) -> Option<u64> {
    Some(match question {
        Question::Exists(path) => exists_seen(path).1,
        Question::Present(path) => present_seen(path).1,
        Question::File(path) => file_seen(path).1,
        Question::Dir(path) => dir_seen(path).1,
        Question::Executable(path) => executable_seen(path).1,
        Question::Opens(path) => opens_seen(path).1,
        Question::Access(path, mode) => access_seen(path, AccessFlags::from_bits(*mode)?).1,
        Question::Stat(path) => meta_seen(fs::metadata(path)).1,
        Question::Lstat(path) => meta_seen(fs::symlink_metadata(path)).1,
        Question::Content(path) => content_seen(path).1,
        Question::Head(path, limit) => head_seen(path, *limit).1,
        Question::Real(path) => real_seen(path).1,
        Question::Names(dir, pattern) => names_seen(dir, pattern).1,
        Question::Cwd => cwd_seen().1,
        Question::Variable(_) | Question::Login | Question::Host => return None,
    })
}

pub(crate) fn exists(path: &Path) -> bool {
    let (found, digest) = exists_seen(path);
    note(|| Question::Exists(path.to_path_buf()), digest);
    found
}

fn exists_seen(path: &Path) -> (bool, u64) {
    flag(path.exists())
}

/// Whether `path` names anything, a link that leads nowhere included.
pub(crate) fn is_present(path: &Path) -> bool {
    let (found, digest) = present_seen(path);
    note(|| Question::Present(path.to_path_buf()), digest);
    found
}

fn present_seen(path: &Path) -> (bool, u64) {
    flag(path.symlink_metadata().is_ok())
}

pub(crate) fn is_file(path: &Path) -> bool {
    let (found, digest) = file_seen(path);
    note(|| Question::File(path.to_path_buf()), digest);
    found
}

fn file_seen(path: &Path) -> (bool, u64) {
    flag(path.is_file())
}

pub(crate) fn is_dir(path: &Path) -> bool {
    let (found, digest) = dir_seen(path);
    note(|| Question::Dir(path.to_path_buf()), digest);
    found
}

fn dir_seen(path: &Path) -> (bool, u64) {
    flag(path.is_dir())
}

/// Whether `path` is a regular file this user may run, as zsh asks it of a
/// command: an execute bit that is another user's does not count.
pub(crate) fn is_executable(path: &Path) -> bool {
    let (found, digest) = executable_seen(path);
    note(|| Question::Executable(path.to_path_buf()), digest);
    found
}

fn executable_seen(path: &Path) -> (bool, u64) {
    let regular = fs::metadata(path).is_ok_and(|meta| meta.is_file());
    flag(regular && nix::unistd::access(path, AccessFlags::X_OK).is_ok())
}

/// Whether `path` opens for reading as a regular file.
pub(crate) fn opens(path: &Path) -> bool {
    let (found, digest) = opens_seen(path);
    note(|| Question::Opens(path.to_path_buf()), digest);
    found
}

fn opens_seen(path: &Path) -> (bool, u64) {
    flag(File::open(path).is_ok_and(|file| file.metadata().is_ok_and(|meta| meta.is_file())))
}

pub(crate) fn access(path: &Path, mode: AccessFlags) -> bool {
    let (allowed, digest) = access_seen(path, mode);
    note(|| Question::Access(path.to_path_buf(), mode.bits()), digest);
    allowed
}

fn access_seen(path: &Path, mode: AccessFlags) -> (bool, u64) {
    flag(nix::unistd::access(path, mode).is_ok())
}

fn flag(value: bool) -> (bool, u64) {
    (value, u64::from(value))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileType {
    File,
    Dir,
    Symlink,
    Other,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "called as std::fs::FileType is"
)]
impl FileType {
    pub(crate) fn is_file(&self) -> bool {
        *self == Self::File
    }

    pub(crate) fn is_dir(&self) -> bool {
        *self == Self::Dir
    }
}

/// The part of a file's metadata a build may read: each field is in the answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Meta {
    kind: FileType,
    mode: u32,
    len: u64,
    modified: Option<SystemTime>,
    stamp: (i64, i64),
}

impl Meta {
    fn of(meta: &Metadata) -> Self {
        let kind = meta.file_type();
        Self {
            kind: match (kind.is_file(), kind.is_dir(), kind.is_symlink()) {
                (true, _, _) => FileType::File,
                (_, true, _) => FileType::Dir,
                (_, _, true) => FileType::Symlink,
                _ => FileType::Other,
            },
            mode: meta.permissions().mode(),
            len: meta.len(),
            modified: meta.modified().ok(),
            stamp: (meta.mtime(), meta.mtime_nsec()),
        }
    }

    pub(crate) fn file_type(&self) -> FileType {
        self.kind
    }

    pub(crate) fn is_file(&self) -> bool {
        self.kind.is_file()
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn modified(&self) -> io::Result<SystemTime> {
        self.modified
            .ok_or_else(|| io::Error::from(ErrorKind::Unsupported))
    }

    fn digest(&self) -> u64 {
        Digest::new(b'm')
            .number(self.kind as u64)
            .number(u64::from(self.mode))
            .number(self.len)
            .number(self.stamp.0.cast_unsigned())
            .number(self.stamp.1.cast_unsigned())
            .finish()
    }
}

pub(crate) fn metadata(path: &Path) -> io::Result<Meta> {
    let (meta, digest) = meta_seen(fs::metadata(path));
    note(|| Question::Stat(path.to_path_buf()), digest);
    meta
}

pub(crate) fn symlink_metadata(path: &Path) -> io::Result<Meta> {
    let (meta, digest) = meta_seen(fs::symlink_metadata(path));
    note(|| Question::Lstat(path.to_path_buf()), digest);
    meta
}

fn meta_seen(meta: io::Result<Metadata>) -> (io::Result<Meta>, u64) {
    let meta = meta.map(|meta| Meta::of(&meta));
    let digest = match &meta {
        Ok(meta) => meta.digest(),
        Err(error) => failure(error),
    };
    (meta, digest)
}

pub(crate) fn read(path: &Path) -> io::Result<Vec<u8>> {
    let (bytes, digest) = content_seen(path);
    note(|| Question::Content(path.to_path_buf()), digest);
    bytes
}

pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read(path)?)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
}

fn content_seen(path: &Path) -> (io::Result<Vec<u8>>, u64) {
    let bytes = fs::read(path);
    let digest = content_digest(&bytes.as_deref());
    (bytes, digest)
}

fn content_digest(content: &Result<&[u8], &io::Error>) -> u64 {
    match content {
        Ok(bytes) => Digest::new(b'c').bytes(bytes).finish(),
        Err(error) => failure(error),
    }
}

/// The first `limit` bytes of a file that opens; fewer when it is shorter.
pub(crate) fn head(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let (bytes, digest) = head_seen(path, limit);
    note(|| Question::Head(path.to_path_buf(), limit), digest);
    bytes
}

fn head_seen(path: &Path, limit: u64) -> (Option<Vec<u8>>, u64) {
    let mut bytes = Vec::new();
    let read = File::open(path).and_then(|file| file.take(limit).read_to_end(&mut bytes));
    match read {
        Ok(_) => {
            let digest = Digest::new(b'h').bytes(&bytes).finish();
            (Some(bytes), digest)
        }
        Err(error) => (None, failure(&error)),
    }
}

pub(crate) fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    let (real, digest) = real_seen(path);
    note(|| Question::Real(path.to_path_buf()), digest);
    real
}

fn real_seen(path: &Path) -> (io::Result<PathBuf>, u64) {
    let real = fs::canonicalize(path);
    let digest = path_digest(&real);
    (real, digest)
}

fn path_digest(path: &io::Result<PathBuf>) -> u64 {
    match path {
        Ok(path) => Digest::new(b'p')
            .bytes(path.as_os_str().as_bytes())
            .finish(),
        Err(error) => failure(error),
    }
}

/// `path` made absolute against the current directory, as `std::path::absolute`.
pub(crate) fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        return std::path::absolute(path);
    }
    let (cwd, digest) = cwd_seen();
    note(|| Question::Cwd, digest);
    cwd.and_then(|_| std::path::absolute(path))
}

fn cwd_seen() -> (io::Result<PathBuf>, u64) {
    let cwd = std::env::current_dir();
    let digest = path_digest(&cwd);
    (cwd, digest)
}

#[derive(Debug)]
pub(crate) struct Entry {
    dir: PathBuf,
    name: OsString,
}

impl Entry {
    pub(crate) fn file_name(&self) -> OsString {
        self.name.clone()
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    pub(crate) fn file_type(&self) -> io::Result<FileType> {
        symlink_metadata(&self.path()).map(|meta| meta.file_type())
    }
}

type Entries = std::vec::IntoIter<io::Result<Entry>>;

pub(crate) fn read_dir(dir: &Path) -> io::Result<Entries> {
    read_dir_matching(dir, "*")
}

/// The entries of `dir` whose names start with `prefix`.
pub(crate) fn read_dir_named(dir: &Path, prefix: &str) -> io::Result<Entries> {
    read_dir_matching(dir, &format!("{}*", Pattern::escape(prefix)))
}

/// The entries of `dir` whose names `pattern` matches, in the order the file
/// system lists them; the others are no part of the answer.
pub(crate) fn read_dir_matching(dir: &Path, pattern: &str) -> io::Result<Entries> {
    let (entries, digest) = names_listed(dir, pattern);
    note(
        || Question::Names(dir.to_path_buf(), pattern.to_string()),
        digest,
    );
    entries.map(Vec::into_iter)
}

// `names_seen` for a record being made: from the listing it has of `dir`,
// or from one read whole now and kept
fn names_listed(dir: &Path, pattern: &str) -> (io::Result<Vec<io::Result<Entry>>>, u64) {
    let recorded =
        RECORD.with_borrow(|record| record.as_ref().is_some_and(|record| record.aside == 0));
    let kept = || LISTED.with_borrow(|listed| listed.get(dir).cloned());
    let Some(listing) = recorded.then(|| kept().or_else(|| listing(dir))).flatten() else {
        return names_seen(dir, pattern);
    };
    let entry = |name: &OsString| Entry {
        dir: dir.to_path_buf(),
        name: name.clone(),
    };
    let found: Vec<Entry> = match pattern.contains(['*', '?', '[', ']']) {
        false => listing
            .named
            .get(OsStr::new(pattern))
            .map(entry)
            .into_iter()
            .collect(),
        true => {
            let pattern = Pattern::new(pattern).ok();
            let wanted = |name: &&OsString| {
                let matches = |pattern: &Pattern| pattern.matches(&name.to_string_lossy());
                pattern.as_ref().is_none_or(matches)
            };
            listing.names.iter().filter(wanted).map(entry).collect()
        }
    };
    let digest = found.iter().fold(Digest::new(b'n'), |digest, entry| {
        digest.bytes(entry.name.as_bytes())
    });
    (Ok(found.into_iter().map(Ok).collect()), digest.finish())
}

// every name in `dir`, kept for the record being made; none when any of it could not be read
fn listing(dir: &Path) -> Option<Rc<Listing>> {
    let names = fs::read_dir(dir)
        .ok()?
        .map(|entry| entry.map(|entry| entry.file_name()));
    let names = names.collect::<io::Result<Vec<OsString>>>().ok()?;
    let named = names.iter().cloned().collect();
    let listing = Rc::new(Listing { names, named });
    LISTED.with_borrow_mut(|listed| listed.insert(dir.to_path_buf(), Rc::clone(&listing)));
    Some(listing)
}

fn names_seen(dir: &Path, pattern: &str) -> (io::Result<Vec<io::Result<Entry>>>, u64) {
    let pattern = Pattern::new(pattern).ok();
    let wanted = |name: &OsString| {
        pattern
            .as_ref()
            .is_none_or(|pattern| pattern.matches(&name.to_string_lossy()))
    };
    let listed = fs::read_dir(dir).map(|entries| {
        entries
            .map(|entry| {
                entry.map(|entry| Entry {
                    dir: dir.to_path_buf(),
                    name: entry.file_name(),
                })
            })
            .filter(|entry| entry.as_ref().map_or(true, |entry| wanted(&entry.name)))
            .collect::<Vec<_>>()
    });
    let digest = match &listed {
        Ok(entries) => entries
            .iter()
            .fold(Digest::new(b'n'), |digest, entry| match entry {
                Ok(entry) => digest.bytes(entry.name.as_bytes()),
                Err(error) => digest.number(failure(error)),
            })
            .finish(),
        Err(error) => failure(error),
    };
    (listed, digest)
}

/// The clock: a build that reads it is not one a later build repeats.
pub(crate) fn now() -> SystemTime {
    volatile();
    SystemTime::now()
}

fn failure(error: &io::Error) -> u64 {
    let code = error
        .raw_os_error()
        .map_or(u64::MAX, |code| u64::from(code.cast_unsigned()));
    Digest::new(b'e')
        .number(code)
        .bytes(error.kind().to_string().as_bytes())
        .finish()
}

/// A new directory for scratch files, removed when dropped. Whether one can
/// be made is no question a record can hold, so a build that makes one
/// outside a kept command leaves no record.
pub(crate) fn scratch(prefix: &str) -> io::Result<TempDir> {
    volatile();
    tempfile::Builder::new().prefix(prefix).tempdir()
}

/// This program's file, links resolved, and what `stat` gives for it.
pub(crate) fn program() -> Option<(PathBuf, Sig)> {
    let path = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let sig = Sig::of(&fs::metadata(&path).ok()?);
    Some((path, sig))
}

/// An answer in 64 bits; the hash is the standard library's, whose form may
/// change with the compiler, as the record's program then does.
pub(crate) struct Digest(DefaultHasher);

impl Digest {
    pub(crate) fn new(kind: u8) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write_u8(kind);
        Self(hasher)
    }

    #[must_use]
    pub(crate) fn number(mut self, number: u64) -> Self {
        self.0.write_u64(number);
        self
    }

    #[must_use]
    pub(crate) fn bytes(mut self, bytes: &[u8]) -> Self {
        self.0.write_usize(bytes.len());
        self.0.write(bytes);
        self
    }

    pub(crate) fn finish(self) -> u64 {
        self.0.finish()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/observe_tests.rs"]
mod tests;
