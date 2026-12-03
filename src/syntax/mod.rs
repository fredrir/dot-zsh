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
    Assign, Command, Cond, For, ForList, Function, If, List, Logic, Program, Redirect,
    RedirectKind, Simple, Sublist, Try, Value, fingerprint, replace_in_functions, same_shape,
};
