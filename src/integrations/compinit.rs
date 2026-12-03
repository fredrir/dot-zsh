//! oh-my-zsh's completion setup, with `compinit -C` while the dump is current.

use std::ops::{Range, RangeInclusive};

use crate::syntax::{self, List};

use crate::syntax::script::{Script, Segment};
use crate::syntax::walk;

const SECTION: u64 = 0xbcc4_7d1b_3a24_559e;

// what compaudit, which compinit -C skips, defines where getent is not a command
const GETENT: &str = "[[ -n $commands[getent] ]] || getent() {\n\
                      if [[ $1 = hosts ]]; then\n\
                      \\sed 's/#.*//' /etc/$1 | \\grep -w $2\n\
                      elif [[ $2 = <-> ]]; then\n\
                      \\grep \":$2:[^:]*$\" /etc/$1\n\
                      else\n\
                      \\grep \"^$2:\" /etc/$1\n\
                      fi\n\
                      }\n";

pub(crate) struct Section {
    pub segments: Range<usize>,
    pub lists: Range<usize>,
    pub lines: RangeInclusive<usize>,
}

pub(crate) fn find(lists: &[List], segments: &[Option<Segment>]) -> Option<Section> {
    let first = segments.iter().position(|segment| {
        segment
            .as_ref()
            .and_then(|segment| walk::sole_simple(&lists[segment.lists.start]))
            .is_some_and(|simple| {
                simple.words.is_empty()
                    && simple
                        .assigns
                        .first()
                        .is_some_and(|assign| assign.name.text() == "zcompdump_refresh")
            })
    })?;
    let last = first
        + segments[first..].iter().position(|segment| {
            segment
                .as_ref()
                .and_then(|segment| walk::sole_simple(&lists[segment.lists.end - 1]))
                .is_some_and(|simple| {
                    walk::words(simple) == ["unset", "-f", "_omz_compdump_has_metadata"]
                })
        })?;
    let owned: Vec<&Segment> = segments[first..=last]
        .iter()
        .map(Option::as_ref)
        .collect::<Option<_>>()?;
    let lists_range = owned[0].lists.start..owned[owned.len() - 1].lists.end;
    if syntax::fingerprint(&lists[lists_range.clone()]) != SECTION {
        return None;
    }
    Some(Section {
        segments: first..last + 1,
        lists: lists_range,
        lines: *owned[0].lines.start()..=*owned[owned.len() - 1].lines.end(),
    })
}

pub(crate) fn text(script: &Script, section: &Section) -> String {
    let original = script.lines(&section.lines);
    let newline = if original.ends_with('\n') { "" } else { "\n" };
    format!(
        "if [[ -r $ZSH_COMPDUMP && -r $ZSH_COMPDUMP.fpath && ! $ZSH_COMPDUMP -nt $ZSH_COMPDUMP.fpath && \"$(<$ZSH_COMPDUMP.fpath)\" == \"${{(F)fpath}}\" ]]; then\n\
         compinit -C -d \"$ZSH_COMPDUMP\"\n\
         {GETENT}\
         unset zcompdump_revision zcompdump_fpath zcompdump_refresh\n\
         unset -f _omz_compdump_has_metadata\n\
         else\n\
         {original}{newline}\
         print -rl -- $fpath 2>/dev/null >| \"$ZSH_COMPDUMP.fpath\"\n\
         fi\n"
    )
}
