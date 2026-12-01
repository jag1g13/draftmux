//! Handoff and draft-creation logic: what `draftmux open`, `draftmux <FILE>`,
//! `show`, `save`, `list`, `restore` and `skill` do, minus the argument
//! parsing, printing and exit codes each binary keeps for itself.
//!
//! The desktop and the headless server build drafts and their agents through
//! the same functions here, so neither compiles against the other: this crate
//! has no gpui dependency.

pub mod agent;
pub mod blank;
pub mod edit;
pub mod list;
pub mod open;
pub mod resources;
pub mod restore;
pub mod sample;
pub mod save;
pub mod show;
pub mod skill;
pub mod source;

use std::io::{self, Write};

use anyhow::{Context as _, Result};

/// Writes `bytes` to `out`. A reader that stops early, as with `| head`,
/// isn't a failure.
pub fn write_output(out: &mut impl Write, bytes: &[u8]) -> Result<()> {
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.context("writing to stdout"),
    }
}
