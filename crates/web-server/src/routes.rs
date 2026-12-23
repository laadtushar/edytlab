//! Every route, in one table (ADR 0013 §2, "Auth on every route").
//!
//! The router is built from [`ROUTES`]: a route marked public is mounted
//! as it is, and every other one behind [`crate::auth::require_user`].
//! `tests/routes_need_sign_in.rs` calls each private route without a session
//! and expects 401, so a route cannot be added without sign-in unless it is
//! listed here as public.

use axum::http::{Method, StatusCode};
use axum::middleware;
use axum::routing::{on, MethodFilter, MethodRouter};
use axum::Router;

use crate::{account, archive, auth, cmd, counters, events, files, security, web, AppState};

/// One route: method, path (axum syntax) and whether it needs no session.
#[derive(Debug, Clone, Copy)]
pub struct Route {
    /// The HTTP method.
    pub method: &'static str,
    /// The path, with `{param}` segments.
    pub path: &'static str,
    /// True only for the routes a signed-out browser must reach.
    pub public: bool,
}

/// Every route the server answers.
pub const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/healthz",
        public: true,
    },
    Route {
        method: "POST",
        path: "/auth/dev-login",
        public: true,
    },
    Route {
        method: "GET",
        path: "/",
        public: true,
    },
    Route {
        method: "GET",
        path: "/assets/{*file}",
        public: true,
    },
    Route {
        method: "POST",
        path: "/auth/session",
        public: true,
    },
    Route {
        method: "POST",
        path: "/api/sign-out",
        public: false,
    },
    Route {
        method: "POST",
        path: "/api/cmd/{name}",
        public: false,
    },
    Route {
        method: "GET",
        path: "/api/events",
        public: false,
    },
    Route {
        method: "GET",
        path: "/api/file",
        public: false,
    },
    Route {
        method: "PUT",
        path: "/api/uploads/{name}",
        public: false,
    },
    Route {
        method: "GET",
        path: "/api/exports/{name}",
        public: false,
    },
    Route {
        method: "GET",
        path: "/api/archive",
        public: false,
    },
    Route {
        method: "GET",
        path: "/api/account",
        public: false,
    },
    Route {
        method: "POST",
        path: "/api/account/delete",
        public: false,
    },
];

async fn healthz() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// The handler for a route in [`ROUTES`].
fn handler(route: &Route) -> MethodRouter<AppState> {
    let filter = match route.method {
        "GET" => MethodFilter::GET,
        "POST" => MethodFilter::POST,
        "PUT" => MethodFilter::PUT,
        other => unreachable!("ROUTES names a method the router does not mount: {other}"),
    };
    match route.path {
        "/healthz" => on(filter, healthz),
        "/auth/dev-login" => on(filter, auth::dev_login),
        "/" => on(filter, web::index),
        "/assets/{*file}" => on(filter, web::asset),
        "/auth/session" => on(filter, auth::supabase_session),
        "/api/sign-out" => on(filter, auth::sign_out),
        "/api/cmd/{name}" => on(filter, cmd::invoke),
        "/api/events" => on(filter, events::stream_events),
        "/api/file" => on(filter, files::file),
        "/api/uploads/{name}" => on(filter, files::upload),
        "/api/exports/{name}" => on(filter, files::export),
        "/api/archive" => on(filter, archive::download),
        "/api/account" => on(filter, account::status),
        "/api/account/delete" => on(filter, account::delete),
        other => unreachable!("ROUTES names a path with no handler: {other}"),
    }
}

/// The server's router over `state`.
///
/// A request log added here (tower-http's `TraceLayer`, or any line that
/// prints a request) logs the path only, never the query string: Supabase's
/// sign-in redirect lands on `/?code=...`, and that code signs the browser in
/// (#1341). Use `uri.path()`, not `uri` or `uri.to_string()`. The deploy
/// kit's Caddy access log follows the same rule.
pub fn router(state: AppState) -> Router {
    let mut public = Router::new();
    let mut private = Router::new();
    for route in ROUTES {
        if route.public {
            public = public.route(route.path, handler(route));
        } else {
            private = private.route(route.path, handler(route));
        }
    }
    let private = private.route_layer(middleware::from_fn_with_state(
        state.clone(),
        auth::require_user,
    ));
    let headers = state.security.clone();
    public
        .merge(private)
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            headers,
            security::add_headers,
        ))
        .layer(middleware::from_fn(counters::count_status))
}

/// The method of a route as `http` names it.
pub fn method(route: &Route) -> Method {
    Method::from_bytes(route.method.as_bytes()).expect("ROUTES holds valid methods")
}
