//! `draftmux show`: the CLI over [`draftmux_handoff::show`].

use std::io;

use anyhow::Result;
use draftmux_handoff::show::{self, Args};
use draftmux_storage::Store;

/// Runs the command against the default drafts directory.
pub fn main(args: Args) -> Result<()> {
    let store = Store::open_default()?;
    show::run(&args, &store, &mut io::stdout().lock(), &mut io::stderr())
}
