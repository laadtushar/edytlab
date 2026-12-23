//! The signed-in user's own account (#1194, #1195).
//!
//! - `GET /api/account`: `{"status": "active"}` or `{"status":
//!   "waitlisted", "position": n}`. The sign-in page calls it right after
//!   sign-in, which is when a new user is admitted or joins the waitlist
//!   ([`crate::admission`]).
//! - `POST /api/account/delete`: deletes the account at once, with no undo
//!   (owner's choice, 2026-12-21). With Supabase sign-in it asks for an
//!   email-link sign-in within [`FRESH_SIGN_IN`], which is the confirmation:
//!   an unattended browser cannot delete the account. Then, in order:
//!   1. refuses (409) while a turn, render or upload runs;
//!   2. writes the tombstone, so no request of the user's gets a workspace
//!      from here on (a sign-in token issued earlier included);
//!   3. closes the live workspace: open tabs hear `workspace://evicted` and
//!      the core's in-memory key cache goes with it;
//!   4. deletes the user at Supabase (Admin API). If that fails nothing has
//!      been deleted: the tombstone is taken back and the answer is 503.
//!      Until it succeeds the tombstone owes it, so if the process stops
//!      between steps 2 and 4 the deletion still finishes: the next start
//!      removes the files and [`finish_sign_in_deletions`] deletes the user
//!      at Supabase, retrying each sweep while Supabase cannot be reached
//!      (one it no longer knows counts as deleted);
//!   5. ends every session of the user, in every browser;
//!   6. deletes `<data-root>/u/<id>/`: projects, uploads, renders, caches,
//!      settings, memory, skills, saved API keys (`cfg/secrets.json`), and
//!      the waitlist place; and any half-sent upload's staging folder,
//!      `<data-root>/staging/<id>/`; and the day's usage counts,
//!      `<data-root>/usage/<id>.json`, so signing up again starts a fresh
//!      allowance (the owner's choice on #1262). Only the tombstone stays,
//!      for `TOMBSTONE_KEEP`. Anything that cannot be removed now is
//!      removed by the next sweep.
//!
//! Backups age out on their own schedule, stated on the privacy page.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::json;

use crate::admission::Standing;
use crate::auth::{session_cookie, session_token, User};
use crate::cmd::{error_body, refusal_status};
use crate::AppState;

/// How recent the email-link sign-in must be to delete the account.
pub const FRESH_SIGN_IN: Duration = Duration::from_secs(10 * 60);

/// The text a deletion without a recent sign-in answers with (403).
pub const SIGN_IN_AGAIN: &str =
    "to delete your account, sign in again with a new email link, then delete within 10 minutes";

/// The text a deletion answers with while a command, render or job of the
/// user's is still running (409).
pub const STILL_RUNNING: &str =
    "something is still running in your account; wait for it to finish, then delete your account";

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

/// Deletes at Supabase the users whose deletion started but whose sign-in
/// record a stopped process never deleted ([`Admission::owed_sign_ins`]).
/// Without Supabase sign-in there is no record, so nothing is owed. A
/// failure leaves the user owed for the next sweep. Run at start and every
/// sweep.
pub async fn finish_sign_in_deletions(
    admission: &crate::admission::Admission,
    supabase: Option<&crate::supabase::Supabase>,
) {
    for user in admission.owed_sign_ins() {
        match supabase {
            None => admission.sign_in_deleted(&user),
            Some(supabase) => match supabase.delete_user(&user).await {
                Ok(()) => {
                    admission.sign_in_deleted(&user);
                    tracing::info!("finished deleting an account at Supabase");
                }
                Err(e) => tracing::warn!(
                    error = %e,
                    "could not delete a deleted account's sign-in at Supabase; the next sweep retries"
                ),
            },
        }
    }
}

/// Calls [`finish_sign_in_deletions`] now and every `period`.
pub fn spawn_sign_in_sweeper(
    admission: std::sync::Arc<crate::admission::Admission>,
    supabase: Option<std::sync::Arc<crate::supabase::Supabase>>,
    period: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            finish_sign_in_deletions(&admission, supabase.as_deref()).await;
        }
    })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `POST /api/account/delete`: deletes everything of the user's. See the
/// module documentation for the order and what each step answers.
pub async fn delete(
    State(state): State<AppState>,
    Extension(User(user)): Extension<User>,
    req: Request,
) -> Response {
    if let Some(supabase) = &state.supabase {
        if !supabase.can_delete_users() {
            return error_body(
                StatusCode::SERVICE_UNAVAILABLE,
                "account deletion is not set up on this server yet; contact support",
            )
            .into_response();
        }
        let signed_in_at =
            session_token(req.headers()).and_then(|t| state.sessions.signed_in_at(t));
        let fresh =
            signed_in_at.is_some_and(|at| unix_now().saturating_sub(at) <= FRESH_SIGN_IN.as_secs());
        if !fresh {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": SIGN_IN_AGAIN, "signInAgain": true })),
            )
                .into_response();
        }
    }
    let busy = || error_body(StatusCode::CONFLICT, STILL_RUNNING).into_response();
    if state.limits.in_flight(&user) {
        return busy();
    }
    let admission = state.registry.admission().clone();
    if let Err(e) = admission.begin_delete(&user) {
        tracing::error!(error = %e, "could not write a deletion tombstone");
        return error_body(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not delete your account",
        )
        .into_response();
    }
    // An upload or turn admitted just before the tombstone holds a lease or
    // a slot; either way the account is left as it was.
    if state.registry.remove(&user).is_err() || state.limits.in_flight(&user) {
        admission.cancel_delete(&user);
        return busy();
    }
    if let Some(supabase) = &state.supabase {
        if let Err(e) = supabase.delete_user(&user).await {
            tracing::warn!(error = %e, "could not delete a user at Supabase; nothing deleted");
            admission.cancel_delete(&user);
            return error_body(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not delete your account just now; nothing was deleted, try again shortly",
            )
            .into_response();
        }
    }
    admission.sign_in_deleted(&user);
    state.sessions.end_user(&user);
    // A half-sent upload's staging folder lives beside the users' folders
    // (`<data-root>/staging/<id>/`); it goes too.
    let staging = crate::files::plain_name(&user).map(|name| state.uploads_dir.join(name));
    let usage = state.usage.clone();
    let removed = tokio::task::spawn_blocking(move || {
        if let Some(dir) = staging {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::error!(error = %e, "could not remove a deleted account's staging")
                }
            }
        }
        let removed = admission.finish_delete(&user);
        // The day's counts in memory go too; their file went above.
        usage.forget(&user);
        removed
    })
    .await;
    match removed {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::error!(error = %e, "a deleted account's folder stays until the sweep")
        }
        Err(e) => tracing::error!(error = %e, "a deleted account's folder stays until the sweep"),
    }
    tracing::info!("deleted an account");
    session_cookie("", Some(0))
}
