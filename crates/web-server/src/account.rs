//! The signed-in user's own account (#1194).
//!
//! `GET /api/account`: `{"status": "active"}` or `{"status": "waitlisted",
//! "position": n}`. The sign-in page calls it right after sign-in, which is
//! when a new user is admitted or joins the waitlist ([`crate::admission`]).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::json;

use crate::admission::Standing;
use crate::auth::User;
use crate::cmd::{error_body, refusal_status};
use crate::AppState;

/// `GET /api/account`: where the user stands.
pub async fn status(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
) -> Response {
    let admission = state.registry.admission().clone();
    let standing = tokio::task::spawn_blocking(move || admission.standing(&user)).await;
    match standing {
        Ok(Ok(Standing::Active)) => Json(json!({ "status": "active" })).into_response(),
        Ok(Ok(Standing::Waitlisted { position })) => {
            Json(json!({ "status": "waitlisted", "position": position })).into_response()
        }
        Ok(Err(refusal)) => {
            error_body(refusal_status(&refusal), &refusal.to_string()).into_response()
        }
        Err(_) => error_body(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not read your account",
        )
        .into_response(),
    }
}
