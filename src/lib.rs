#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod build;
mod compile;
mod config;
pub mod diag;
mod emit;
mod eval;
mod exec;
pub mod integrations;
mod syntax;
pub mod verify;

pub use build::{Built, Options, build, default_config, origins};
