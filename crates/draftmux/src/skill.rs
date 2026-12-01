//! `draftmux skill`: prints the agent skill's instructions, and installs the
//! stub skill that loads them, so the instructions always match the installed
//! binary. [`draftmux_handoff::skill`] holds what both binaries share.

use std::io;

use anyhow::Result;
use draftmux_handoff::skill::{self, Args, Entry, Install, Outcome};
use draftmux_handoff::write_output;
use draftmux_settings::tilde_path;

/// Returns the process exit code.
pub fn main(args: Args) -> Result<u8> {
    match args.command {
        None => {
            let handoff = skill::handoff_here();
            write_output(&mut io::stdout().lock(), skill::body(handoff).as_bytes()).map(|()| 0)
        }
        Some(skill::Command::Install) => report(skill::install_here()?),
    }
}

/// Prints where each skill went, returning the exit code for the report.
fn report(install: Install) -> Result<u8> {
    let mut failed = false;
    for Entry {
        agent,
        path,
        outcome,
    } in install.entries
    {
        let path = tilde_path(&path, &install.home).display().to_string();
        match outcome {
            Outcome::Installed => println!("installed the draftmux skill for {agent} at {path}"),
            Outcome::Updated => println!("updated the draftmux skill for {agent} at {path}"),
            Outcome::Present => println!("the draftmux skill for {agent} is already at {path}"),
            Outcome::Taken => println!(
                "skipped {agent}: {path} already exists and draftmux didn't install it; remove it and run this again to replace it"
            ),
            Outcome::AgentsSkill => {
                println!("skipped {agent}: every pi profile already loads {path}")
            }
            Outcome::Failed(err) => {
                failed = true;
                eprintln!("draftmux: installing for {agent} at {path}: {err:#}");
            }
        }
    }
    Ok(if failed { 1 } else { 0 })
}
