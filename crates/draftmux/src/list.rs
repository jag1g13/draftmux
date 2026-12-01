//! `draftmux list`: the CLI over [`draftmux_handoff::list`].

use std::io;

use anyhow::Result;
use draftmux_handoff::list::{self, Args};
use draftmux_storage::Store;

/// Runs the command against the default drafts directory.
pub fn main(args: Args) -> Result<()> {
    let store = Store::open_default()?;
    let home = std::env::home_dir();
    list::run(
        &args,
        &store,
        home.as_deref(),
        &mut io::stdout().lock(),
        &mut io::stderr(),
    )
}
