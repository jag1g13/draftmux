//! `draftmux restore`: the CLI over [`draftmux_handoff::restore`], which asks
//! the running app to focus the restored draft over the socket.

use std::io;

use anyhow::Result;
use draftmux_handoff::restore::{self, Args};
use draftmux_storage::Store;

use crate::ipc;

/// Runs the command and returns the process exit code.
pub fn main(args: Args) -> Result<u8> {
    restore::run(
        &args,
        &Store::open_default()?,
        |id| ipc::send_if_running(&ipc::Request::Focus { id: id.to_owned() }),
        &mut io::stderr(),
    )
}
