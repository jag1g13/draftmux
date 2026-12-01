//! The bearer token that guards the API, and the `server.json` that records
//! where the running server is.
//!
//! On first start the server generates a 32-byte token and writes it beside
//! the drafts, in a file only its owner can read. The page gets the token from
//! the URL *fragment*, which never reaches a server log or a `Referer`, and
//! sends it as an `Authorization: Bearer` header from then on. There are no
//! cookies, so there is nothing to forge or replay across origins.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use rand::TryRngCore as _;
use serde::{Deserialize, Serialize};

use crate::config::INFO_FILE;

/// How many random bytes a token holds.
pub const TOKEN_BYTES: usize = 32;
/// The header a request carries the token in.
pub const HEADER: &str = "authorization";

/// A random token, lower-case hex so it survives a URL fragment untouched.
pub fn generate_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    // The OS rng only fails when the platform's randomness is broken; a
    // server that couldn't get a token couldn't guard anything, so this
    // doesn't pretend otherwise.
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .expect("no operating-system randomness to make a token from");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a running server records about itself, for the CLI's IPC calls and
/// for the next start to reuse rather than hand out a second token.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
}

impl Info {
    pub fn new(port: u16, token: String) -> Self {
        Self {
            port,
            token,
            pid: std::process::id(),
            started_at: Utc::now(),
        }
    }

    /// The path `server.json` is kept at in `data`.
    pub fn path(data: &Path) -> PathBuf {
        data.join(INFO_FILE)
    }

    /// The recorded server, when the file exists and holds one.
    pub fn read(data: &Path) -> Result<Option<Info>> {
        let path = Self::path(data);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Info>(&bytes)
                .with_context(|| format!("reading {}", path.display()))
                .map(Some),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(anyhow::Error::new(err).context(format!("reading {}", path.display()))),
        }
    }

    /// Records this server, readable only by its owner: the file holds the
    /// token. Written whole and moved into place, so a reader never sees a
    /// half-written file.
    pub fn write(&self, data: &Path) -> Result<()> {
        std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
        let path = Self::path(data);
        let temp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).context("serializing server.json")?;
        std::fs::write(&temp, bytes).with_context(|| format!("writing {}", temp.display()))?;
        self.restrict(&temp)?;
        std::fs::rename(&temp, &path)
            .with_context(|| format!("moving {} into place", temp.display()))?;
        self.restrict(&path)?;
        Ok(())
    }

    /// The ready-to-open URL: the token after `#`, so it stays out of request
    /// lines and referrers.
    pub fn url(&self, host: &str) -> String {
        format!("http://{host}:{}/#{}", self.port, self.token)
    }

    #[cfg(unix)]
    fn restrict(&self, path: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting {}", path.display()))
    }

    /// Windows has no per-file mode to set here; the data directory is the
    /// user's own.
    #[cfg(not(unix))]
    fn restrict(&self, _path: &Path) -> Result<()> {
        Ok(())
    }
}

/// The token every API request and WebSocket upgrade must present.
#[derive(Clone, Debug)]
pub struct Auth {
    token: String,
}

impl Auth {
    pub fn new(token: String) -> Self {
        Self { token }
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Whether `headers` carry the token, in the `Authorization` header or the
    /// `Sec-WebSocket-Protocol` a browser can set and a page cannot read.
    pub fn authorized(&self, headers: &HeaderMap) -> bool {
        let bearer = format!("Bearer {}", self.token);
        headers
            .get(HEADER)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value == bearer)
    }

    /// The `#token` part of the URL to hand the page.
    pub fn fragment(&self) -> String {
        format!("#{}", self.token)
    }
}

/// Whether an upgrade's `Origin` may be served. Bound to one host, any origin
/// from that host is the same machine talking to itself. Bound to every
/// interface, only the configured host is allowed, because a page on any other
/// site could otherwise ride along on the LAN server.
///
/// Requests with no `Origin` at all — curl, the CLI, a health probe — are
/// allowed: a browser always sends one.
pub fn allowed_origin(origin: Option<&str>, host: &str, open_to_all_interfaces: bool) -> bool {
    let Some(origin) = origin else { return true };
    if !open_to_all_interfaces {
        return true;
    }
    let Some(authority) = origin.split('/').nth(2) else {
        return false;
    };
    // The host without its port, keeping a bracketed IPv6 literal whole.
    let found = match authority.strip_prefix('[') {
        Some(bracketed) => match bracketed.split_once(']') {
            Some((address, _port)) => address,
            None => return false,
        },
        None => authority
            .split_once(':')
            .map_or(authority, |(host, _port)| host),
    };
    !found.is_empty() && found == host
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_wide_enough() {
        let first = generate_token();
        assert_eq!(first.len(), TOKEN_BYTES * 2);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, generate_token());
    }

    #[test]
    fn info_round_trips_and_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Info::read(dir.path()).unwrap(), None);

        let info = Info {
            port: 7433,
            token: generate_token(),
            pid: 4242,
            started_at: Utc::now(),
        };
        info.write(dir.path()).unwrap();
        assert_eq!(Info::read(dir.path()).unwrap().unwrap(), info);

        let text = std::fs::read_to_string(Info::path(dir.path())).unwrap();
        assert!(text.contains("\"startedAt\""), "{text}");
        assert!(text.contains(&info.token), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(Info::path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "server.json is owner-only");
        }
    }

    #[test]
    fn the_url_keeps_the_token_in_the_fragment() {
        let info = Info {
            port: 7433,
            token: "aabb".into(),
            pid: 1,
            started_at: Utc::now(),
        };
        assert_eq!(info.url("127.0.0.1"), "http://127.0.0.1:7433/#aabb");
    }

    fn bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, format!("Bearer {token}").parse().unwrap());
        headers
    }

    #[test]
    fn only_the_exact_bearer_token_is_authorized() {
        let auth = Auth::new("aabb".into());
        assert!(auth.authorized(&bearer("aabb")));
        assert!(!auth.authorized(&bearer("aabbcc")));
        assert!(!auth.authorized(&bearer("AABB")));
        assert!(!auth.authorized(&HeaderMap::new()));

        let mut wrong_scheme = HeaderMap::new();
        wrong_scheme.insert(HEADER, "Token aabb".parse().unwrap());
        assert!(!auth.authorized(&wrong_scheme));
    }

    #[test]
    fn a_host_bound_server_accepts_any_origin() {
        assert!(allowed_origin(None, "127.0.0.1:7433", false));
        assert!(allowed_origin(
            Some("http://evil.example"),
            "127.0.0.1:7433",
            false
        ));
    }

    #[test]
    fn a_publicly_bound_server_only_takes_its_own_host() {
        assert!(allowed_origin(
            Some("http://10.0.0.5:7433"),
            "10.0.0.5",
            true
        ));
        assert!(allowed_origin(Some("http://10.0.0.5"), "10.0.0.5", true));
        assert!(allowed_origin(
            Some("http://[fd00::5]:7433"),
            "fd00::5",
            true
        ));
        assert!(allowed_origin(None, "10.0.0.5", true));
        assert!(!allowed_origin(
            Some("http://evil.example"),
            "10.0.0.5",
            true
        ));
        assert!(!allowed_origin(
            Some("http://localhost:7433"),
            "10.0.0.5",
            true
        ));
        assert!(!allowed_origin(Some("not-a-url"), "10.0.0.5", true));
    }
}
