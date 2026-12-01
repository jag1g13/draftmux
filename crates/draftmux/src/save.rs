//! `draftmux save`: the CLI over [`draftmux_handoff::save`].

use std::io;

use anyhow::Result;
use draftmux_handoff::save::{self, Args};
use draftmux_storage::Store;

/// Runs the command against the default drafts directory.
pub fn main(args: Args) -> Result<()> {
    let store = Store::open_default()?;
    save::run(&args, &store, &mut io::stdout().lock(), &mut io::stderr())
}
