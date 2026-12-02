//! The HTTP surface: the router, the token check that guards the API, and the
//! health endpoint a container probes.
//!
//! `/healthz` and the static assets stay open — they carry nothing a token
//! protects, and a healthcheck can't present one. Everything under `/api` (and
//! the WebSocket, when it lands) answers only to a request bearing the token in
//! `server.json`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use axum::{Json, Router, middleware};
use serde::Serialize;

use crate::Server;
use crate::assets;
use crate::auth::Auth;

/// The router every listener serves: `/healthz`, the guarded `/api`, and the
/// web assets behind everything else.
pub fn router(server: Arc<Server>) -> Router {
    let api =
        Router::new()
            .route("/version", get(version))
            .route_layer(middleware::from_fn_with_state(
                server.auth.clone(),
                require_token,
            ));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/ws", get(crate::ws::handle))
        .nest("/api", api)
        .merge(assets::router())
        .with_state(server)
}

/// Whether this server is up, for a container's healthcheck and for the CLI to
/// find one that answers.
async fn healthz() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct Version {
    version: &'static str,
}

/// What the server is running, which the page checks against its own build.
async fn version() -> Json<Version> {
    Json(Version {
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// Answers 401 unless the request carries the token, so a page that lost it
/// finds out from the body rather than from a silent empty draft list.
async fn require_token(State(auth): State<Arc<Auth>>, request: Request, next: Next) -> Response {
    if auth.authorized(request.headers()) {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [("content-type", "text/plain; charset=utf-8")],
        "a valid token is required; open Draftmux from the URL it printed",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;

    use super::*;
    use crate::config::Config;

    fn server() -> Arc<Server> {
        let config = Config {
            bind: SocketAddr::from(([127, 0, 0, 1], 7433)),
            assets: std::env::temp_dir(),
        };
        Arc::new(Server::new(
            config,
            Arc::new(Auth::new("aabb".into())),
            draftmux_storage::Store::new(std::env::temp_dir()),
        ))
    }

    async fn body(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    async fn get(router: &Router, path: &str, token: Option<&str>) -> Response {
        let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
        if let Some(token) = token {
            *request.headers_mut() = {
                let mut headers = axum::http::HeaderMap::new();
                headers.insert(
                    header::AUTHORIZATION,
                    format!("Bearer {token}").parse().unwrap(),
                );
                headers
            };
        }
        router.clone().oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn the_health_endpoint_needs_no_token() {
        let router = router(server());
        let response = get(&router, "/healthz", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body(response).await, "ok");
    }

    #[tokio::test]
    async fn the_api_answers_only_to_the_right_token() {
        let router = router(server());

        let without = get(&router, "/api/version", None).await;
        assert_eq!(without.status(), StatusCode::UNAUTHORIZED);
        assert!(body(without).await.contains("a valid token is required"));

        let wrong = get(&router, "/api/version", Some("deadbeef")).await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        let right = get(&router, "/api/version", Some("aabb")).await;
        assert_eq!(right.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body(right).await).unwrap();
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn a_mistyped_endpoint_is_a_404_and_not_the_page() {
        let router = router(server());
        let response = get(&router, "/api/nonsense", Some("aabb")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(!body(response).await.contains("<html"));
    }

    #[tokio::test]
    async fn a_missing_build_of_the_assets_says_how_to_make_one() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            bind: SocketAddr::from(([127, 0, 0, 1], 7433)),
            assets: dir.path().to_path_buf(),
        };
        let server = Arc::new(Server::new(
            config,
            Arc::new(Auth::new("aabb".into())),
            draftmux_storage::Store::new(dir.path()),
        ));
        let response = get(&router(server), "/some/route", None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(body(response).await.contains("npm run build"));
    }

    #[tokio::test]
    async fn a_built_page_is_served_fresh_and_a_bundled_asset_forever() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>draftmux</html>").unwrap();
        std::fs::write(dir.path().join("assets/index-abc.js"), "console.log(1)").unwrap();

        let config = Config {
            bind: SocketAddr::from(([127, 0, 0, 1], 7433)),
            assets: dir.path().to_path_buf(),
        };
        let router = router(Arc::new(Server::new(
            config,
            Arc::new(Auth::new("aabb".into())),
            draftmux_storage::Store::new(dir.path()),
        )));

        let page = get(&router, "/", None).await;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(
            page.headers()["cache-control"],
            axum::http::HeaderValue::from_static(assets::FRESH)
        );
        assert_eq!(body(page).await, "<html>draftmux</html>");

        // A route the page owns, not a file, still lands on the page.
        let app = get(&router, "/d/abc123", None).await;
        assert_eq!(app.status(), StatusCode::OK);
        assert_eq!(body(app).await, "<html>draftmux</html>");

        let asset = get(&router, "/assets/index-abc.js", None).await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(
            asset.headers()["cache-control"],
            axum::http::HeaderValue::from_static(assets::IMMUTABLE)
        );
    }
}
