pub(crate) mod edits;
pub(crate) mod known;
pub(crate) mod lexer;
pub(crate) mod quote;
pub(crate) mod scan;
pub(crate) mod script;
mod shucked;
mod tree;
pub(crate) mod walk;

pub(crate) use tree::{
    ArmEnd, Assign, Assigned, Brace, BraceKind, Case, Command, Cond, Flow, For, ForList, Function,
    If, Index, List, Logic, Operation, Param, Part, Pipe, Plain, Program, Redirect, RedirectKind,
    Simple, Sublist, Subscript, Try, Value, Word, fingerprint, replace_in_functions,
    replace_outside_functions, same_shape,
};
