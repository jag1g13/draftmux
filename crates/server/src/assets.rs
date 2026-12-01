//! Serving the built web assets out of `web/dist`.
//!
//! Vite writes a hashed bundle under `assets/` and an `index.html` that names
//! it, so the bundle can be cached forever while the page around it may never
//! be. Paths the files themselves don't answer fall back to that page, where
//! the client-side router takes over — except under a prefix the server owns,
//! which stay 404s so a mistyped endpoint never looks like the app.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::{Router, middleware};

use crate::Server;

/// How long a hashed asset may be cached: a year, and immutable because its
/// name carries its content.
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// The page is re-checked every time, or a client keeps asking an old bundle
/// for a route the new one dropped.
pub const FRESH: &str = "no-store";

/// The router serving the assets, with the page behind anything that isn't a
/// file. A missing build isn't fatal: `/healthz` and the API still answer,
/// which is what a container's healthcheck needs before the assets exist.
pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .fallback(files)
        .layer(middleware::from_fn(cache_control))
}

/// The file `url_path` names inside `assets`, or `None` when it names nothing
/// inside it. `..`, absolute paths and any other attempt to climb out of the
/// directory are refused, so a request can't read the rest of the disk.
pub fn resolve(assets: &Path, url_path: &str) -> Option<PathBuf> {
    let mut path = assets.to_path_buf();
    for part in url_path.split('/') {
        match part {
            "" | "." => {}
            ".." | "%" => return None,
            // Percent-encoding is what a browser writes for a space or a
            // non-ASCII file name; the built bundle holds none, so refusing
            // anything else keeps a decoder elsewhere from disagreeing.
            _ if part.contains('%') => return None,
            name => {
                let name = Component::Normal(name.as_ref());
                if matches!(part.as_bytes().first(), Some(b'\\')) {
                    return None;
                }
                path.push(name);
            }
        }
    }
    path.is_file().then_some(path)
}

/// The cache policy of one path.
pub fn cache_policy(path: &str) -> &'static str {
    if path.starts_with("/assets/") {
        IMMUTABLE
    } else {
        FRESH
    }
}

/// The content type of a built file, by extension. Anything not built here is
/// served as a stream rather than claimed to be something it may not be.
pub fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn cache_control(request: Request, next: middleware::Next) -> Response {
    let policy = cache_policy(request.uri().path());
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        policy.parse().expect("a valid policy"),
    );
    response
}

/// One file, or the page, or a 404 that says what's missing.
async fn files(State(server): State<Arc<Server>>, request: Request) -> Response {
    let path = request.uri().path();
    let assets = &server.config.assets;
    let file = resolve(assets, path).or_else(|| {
        served_by_the_page(path)
            .then(|| index(assets))
            .filter(|index| index.is_file())
    });
    let Some(file) = file else {
        return not_found(path, assets);
    };
    let content_type = content_type(&file);
    match std::fs::read(&file) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(bytes))
            .expect("a response built from a status, a header and a body"),
        Err(err) => {
            tracing::warn!("reading {}: {err}", file.display());
            not_found(path, assets)
        }
    }
}

/// Whether `path` is one of the app's own routes rather than a server
/// endpoint.
pub fn served_by_the_page(path: &str) -> bool {
    !["/api", "/ws", "/healthz"]
        .iter()
        .any(|owned| path == *owned || path.starts_with(&format!("{owned}/")))
}

fn index(assets: &Path) -> PathBuf {
    assets.join("index.html")
}

fn not_found(path: &str, assets: &Path) -> Response {
    let hint = if index(assets).is_file() {
        String::new()
    } else {
        format!(
            "\nThe web assets aren't there: no {}.\nBuild them with `npm run build` in \
             `web/`, or point --assets at a built directory.",
            index(assets).display()
        )
    };
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(format!("no {path} at this address.{hint}")))
        .expect("a response built from a status, a header and a body")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashed_assets_are_cached_forever_and_the_page_never_is() {
        assert_eq!(cache_policy("/assets/index-Dh9x2sJa.js"), IMMUTABLE);
        assert_eq!(cache_policy("/assets/markup_bg-Dh9x2sJa.wasm"), IMMUTABLE);
        assert_eq!(cache_policy("/"), FRESH);
        assert_eq!(cache_policy("/index.html"), FRESH);
        assert_eq!(cache_policy("/favicon.svg"), FRESH);
    }

    #[test]
    fn only_the_apps_own_routes_fall_back_to_the_page() {
        assert!(served_by_the_page("/"));
        assert!(served_by_the_page("/d/abc123"));
        assert!(served_by_the_page("/settings"));
        assert!(!served_by_the_page("/api"));
        assert!(!served_by_the_page("/api/settings"));
        assert!(!served_by_the_page("/ws"));
        assert!(!served_by_the_page("/healthz"));
    }

    #[test]
    fn files_are_found_by_their_built_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("index.html"), "page").unwrap();
        std::fs::write(dir.path().join("assets/index-abc.js"), "js").unwrap();

        assert_eq!(
            resolve(dir.path(), "/index.html"),
            Some(dir.path().join("index.html"))
        );
        assert_eq!(
            resolve(dir.path(), "/assets/index-abc.js"),
            Some(dir.path().join("assets/index-abc.js"))
        );
        // A directory, a missing file and the root itself name no file.
        assert_eq!(resolve(dir.path(), "/assets"), None);
        assert_eq!(resolve(dir.path(), "/assets/gone.js"), None);
        assert_eq!(resolve(dir.path(), "/"), None);
    }

    #[test]
    fn nothing_climbs_out_of_the_assets_directory() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().parent().unwrap().join("outside.html");
        std::fs::write(&outside, "secret").unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(&assets).unwrap();

        for path in [
            "/../outside.html",
            "/../../outside.html",
            "/./../outside.html",
            "//outside.html",
            "/%2e%2e/outside.html",
            "/..%2foutside.html",
            "/assets/../../../outside.html",
        ] {
            assert_eq!(resolve(&assets, path), None, "{path} escaped");
        }
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn built_files_are_named_by_their_kind() {
        for (name, kind) in [
            ("index.html", "text/html; charset=utf-8"),
            ("index-abc.js", "text/javascript; charset=utf-8"),
            ("site-abc.css", "text/css; charset=utf-8"),
            ("markup_bg.wasm", "application/wasm"),
            ("favicon.svg", "image/svg+xml"),
            ("chunk-abc.map", "application/json"),
            ("something-else", "application/octet-stream"),
        ] {
            assert_eq!(content_type(Path::new(name)), kind, "{name}");
        }
    }
}
