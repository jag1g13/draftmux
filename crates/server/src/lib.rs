//! A headless Draftmux: the same drafts, sessions and agents the desktop app
//! drives, served to a browser over HTTP and WebSocket.
//!
//! The server never depends on the gpui app crate. Everything it shares with
//! the desktop lives in the gpui-free crates (`draftmux-core`, `draftmux-agent`,
//! `draftmux-selection`, …), so both frontends read and write the same draft
//! directory.
//!
//! This module is the library half of the binary: configuration, the bearer
//! token that guards the API, the router, and the state the actors attach to.

pub mod actor;
pub mod assets;
pub mod auth;
pub mod config;
pub mod http;
pub mod proto;
pub mod ws;

use std::sync::Arc;

use draftmux_storage::Store;

/// Everything a request handler needs: read-only configuration, the bearer
/// token, the shared draft store, and the hub that owns session actors.
pub struct Server {
    pub config: config::Config,
    pub auth: Arc<auth::Auth>,
    pub store: Store,
    pub hub: actor::Hub,
}

impl Server {
    pub fn new(config: config::Config, auth: Arc<auth::Auth>, store: Store) -> Self {
        let hub = actor::Hub::new(store.clone());
        Self {
            config,
            auth,
            store,
            hub,
        }
    }
}
