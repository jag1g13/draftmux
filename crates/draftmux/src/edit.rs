//! `draftmux <FILE>`: creates or finds the draft for a file with
//! [`draftmux_handoff::edit`], then asks the running app to focus it.

use std::path::Path;

use anyhow::{Context as _, Result};
use draftmux_handoff::{edit, open};
use draftmux_storage::Store;

use crate::ipc;

/// Opens `file` in the app, creating its draft if needed.
pub fn main(file: &Path) -> Result<u8> {
    let home = std::env::home_dir().context("no home directory")?;
    let store = Store::open_default()?;
    let claude_config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from);
    let env = edit::Env {
        home: &home,
        claude: &open::claude_available,
        claude_config_dir: claude_config_dir.as_deref(),
    };
    let draft = edit::find_or_create(&store, &open::load_settings(), file, &env)?;
    match ipc::send(&ipc::Request::Focus {
        id: draft.id.clone(),
    }) {
        Ok(()) => Ok(0),
        Err(err) => {
            eprintln!(
                "draftmux: couldn't show {} in the app: {err:#}\n\
                 draftmux: run `draftmux focus {}` to try again",
                file.display(),
                draft.id
            );
            Ok(1)
        }
    }
}
