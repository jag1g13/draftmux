//! Where the server listens, whose drafts it serves and what it serves from.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Args;

/// The port a plain `draftmux-server` listens on. The container publishes the
/// same number.
pub const DEFAULT_PORT: u16 = 7433;
/// Overrides the whole `host:port`, including the host.
pub const BIND_VAR: &str = "DRAFTMUX_BIND";
/// Overrides only the port of the bound address.
pub const PORT_VAR: &str = "DRAFTMUX_PORT";
/// Where `web/dist` is, when the server wasn't built with its assets inside.
pub const ASSETS_VAR: &str = "DRAFTMUX_ASSETS";
/// The name of the file [`crate::auth::Info`] is kept in, in the data
/// directory.
pub const INFO_FILE: &str = "server.json";

/// The server's own settings, resolved once at startup. The drafts directory
/// comes from [`draftmux_storage::data_dir`], the variable the desktop honours
/// too, so both frontends can share one directory.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub assets: PathBuf,
}

/// The command line that decides them. Later tasks add the CLI subcommands
/// that talk to a running server.
#[derive(Args, Debug)]
pub struct ArgsCli {
    /// The address to listen on, such as `0.0.0.0:7433`. `$DRAFTMUX_BIND`
    /// says the same.
    #[arg(long, value_name = "HOST[:PORT]")]
    pub bind: Option<String>,
    /// The port to listen on, on the bound host. `$DRAFTMUX_PORT` says the
    /// same, and loses to a port in `--bind`.
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// The directory holding the built web assets. `$DRAFTMUX_ASSETS` says
    /// the same.
    #[arg(long, value_name = "DIR")]
    pub assets: Option<PathBuf>,
}

/// The environment the server starts in, taken out of [`Config::resolve`] so
/// the resolution is testable without touching the process.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub assets: Option<PathBuf>,
}

impl Env {
    pub fn from_process() -> Self {
        Self {
            bind: std::env::var(BIND_VAR).ok(),
            port: std::env::var(PORT_VAR).ok().and_then(|v| v.parse().ok()),
            assets: std::env::var_os(ASSETS_VAR).map(PathBuf::from),
        }
    }
}

impl Config {
    /// Resolves the command line, then the environment, then the defaults.
    pub fn resolve(args: &ArgsCli, env: &Env) -> Result<Self> {
        Ok(Self {
            bind: address(args, env)?,
            assets: args
                .assets
                .clone()
                .or_else(|| env.assets.clone())
                .unwrap_or_else(default_assets),
        })
    }

    /// The address to listen on. `0.0.0.0` means every interface, which is
    /// what a container does; anything else stays on one host.
    pub fn bind(&self) -> SocketAddr {
        self.bind
    }

    pub fn listens_on_all_interfaces(&self) -> bool {
        self.bind.ip().is_unspecified()
    }

    /// The drafts directory, which the desktop and the CLI share.
    pub fn drafts(&self) -> Result<PathBuf> {
        Ok(draftmux_storage::data_dir()?.join("drafts"))
    }

    /// The file the port, token, pid and start time are recorded in, for the
    /// CLI and the next start to read.
    pub fn info_file(&self) -> Result<PathBuf> {
        Ok(draftmux_storage::data_dir()?.join(INFO_FILE))
    }
}

fn address(args: &ArgsCli, env: &Env) -> Result<SocketAddr> {
    let given = args.bind.as_deref().or(env.bind.as_deref());
    let port = |text: &str| text.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
    let explicit = args
        .port
        .or(env.port)
        .or_else(|| args.bind.as_deref().and_then(port))
        .or_else(|| env.bind.as_deref().and_then(port));
    let port = explicit.unwrap_or(DEFAULT_PORT);
    let Some(given) = given else {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    };
    if let Ok(socket) = given.parse::<SocketAddr>() {
        return Ok(socket);
    }
    let ip = given
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .with_context(|| {
            format!("invalid {BIND_VAR} or --bind {given}: expected HOST or HOST:PORT")
        })?;
    Ok(SocketAddr::new(ip, port))
}

/// `web/dist` beside a source checkout, which is what `cargo run` serves. An
/// installed or containerised server is told where its assets are, or carries
/// them inside its binary.
fn default_assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|crates| crates.parent())
        .map(|repo| repo.join("web/dist"))
        .unwrap_or_else(|| PathBuf::from("web/dist"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(bind: Option<&str>, port: Option<u16>) -> ArgsCli {
        ArgsCli {
            bind: bind.map(str::to_string),
            port,
            assets: None,
        }
    }

    #[test]
    fn the_default_is_one_host_on_the_documented_port() {
        let config = Config::resolve(&args(None, None), &Env::default()).unwrap();
        assert_eq!(config.bind(), ([127, 0, 0, 1], DEFAULT_PORT).into());
        assert!(!config.listens_on_all_interfaces());
    }

    #[test]
    fn a_port_from_the_environment_is_honoured() {
        let env = Env {
            bind: Some("0.0.0.0".into()),
            port: Some(8123),
            assets: Some("/srv/web".into()),
        };
        let config = Config::resolve(&args(None, None), &env).unwrap();
        assert!(config.listens_on_all_interfaces());
        assert_eq!(config.bind().port(), 8123);
        assert_eq!(config.assets, PathBuf::from("/srv/web"));
    }

    #[test]
    fn the_command_line_beats_the_environment() {
        let env = Env {
            bind: Some("0.0.0.0:9999".into()),
            port: Some(9999),
            assets: None,
        };
        let config = Config::resolve(&args(Some("127.0.0.1:7433"), Some(1)), &env).unwrap();
        assert_eq!(config.bind(), ([127, 0, 0, 1], 7433).into());
    }

    #[test]
    fn a_port_in_the_bind_wins_over_a_lone_port_flag() {
        let config =
            Config::resolve(&args(Some("0.0.0.0:8000"), Some(9000)), &Env::default()).unwrap();
        assert_eq!(config.bind().port(), 8000);
    }

    #[test]
    fn a_bind_without_a_port_keeps_the_default_port() {
        let config = Config::resolve(&args(Some("127.0.0.1"), None), &Env::default()).unwrap();
        assert_eq!(config.bind().ip(), IpAddr::from([127, 0, 0, 1]));
        assert_eq!(config.bind().port(), DEFAULT_PORT);
    }

    #[test]
    fn a_nonsense_bind_says_what_was_wrong() {
        let err = Config::resolve(&args(Some("nonsense"), None), &Env::default()).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("expected HOST or HOST:PORT"), "{message}");
    }
}
