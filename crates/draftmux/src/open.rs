//! `draftmux open`: reads `--summary` from stdin, creates the draft with
//! [`draftmux_handoff::open`], prints its ID, then asks the running app to
//! focus it.

use anyhow::{Context as _, Result};
use draftmux_handoff::open::{self, Args};
use draftmux_storage::Store;

use crate::ipc;

/// Runs the command and returns the process exit code.
pub fn main(args: Args) -> Result<u8> {
    let pi = open::pi_command;
    let claude = open::claude_available;
    let settings = open::load_settings();
    let mut args = args;
    if args.summary {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .context("reading the summary from stdin")?;
        args.summary_text = Some(text);
    }
    let draft = open::create(&args, &Store::open_default()?, &pi, &claude, &settings)?;
    // Printed before focusing: the draft exists and `show` can read it even
    // if the app can't be reached.
    println!("{}", draft.id);
    match ipc::send(&ipc::Request::Focus {
        id: draft.id.clone(),
    }) {
        Ok(()) => Ok(0),
        Err(err) => {
            eprintln!(
                "draftmux: created the draft but couldn't focus it in the app: {err:#}\n\
                 draftmux: the draft is in {}; run `draftmux focus {}` to try again\n\
                 draftmux: don't run open again, that creates another draft",
                draft.dir.display(),
                draft.id
            );
            Ok(1)
        }
    }
}
