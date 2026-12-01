//! Windows releases aren't replaced in place: the running executable can't
//! be renamed over, and a release is installed by hand from its download.

use anyhow::Result;

use super::{Ineligible, Release};

/// No copy on Windows installs updates itself.
pub enum Installation {}

/// A release tree is told to download the update; anything else is a
/// development build.
pub fn installation() -> Result<Installation, Ineligible> {
    let exe = draftmux_handoff::resources::exe().map_err(|_| Ineligible::Development)?;
    draftmux_handoff::resources::release_root(&exe).ok_or(Ineligible::Development)?;
    Err(Ineligible::Manual)
}

pub fn install(_: &Release, installation: &Installation) -> Result<()> {
    match *installation {}
}
