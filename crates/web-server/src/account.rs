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
//!      (a user Supabase says it does not know counts as deleted);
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
//! Steps 2 to 6 run in a task of their own, so a client that hangs up
//! cannot stop them halfway; if that task fails anyway, the sweeps finish
//! the deletion. If a tombstone cannot be taken back (steps 3 and 4), it
//! would finish the deletion at the next start, so the deletion goes ahead
//! at once instead: the sessions end, the answer is 202, and the sweeps
//! remove the rest within the hour.
//!
//! Backups age out on their own schedule, stated on the privacy page.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::json;

use crate::admission::{Admission, Standing};
use crate::auth::{session_cookie, session_token, User};
use crate::cmd::{error_body, refusal_answer};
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
        Ok(Err(refusal)) => refusal_answer(&refusal),
        Err(_) => error_body(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not read your account",
        )
        .into_response(),
    }
}

/// Deletes at Supabase the users whose deletion started but whose sign-in
/// record a stopped process never deleted ([`Admission::owed_sign_ins`]).
/// A failure leaves the user owed for the next sweep. So does a server
/// started without Supabase sign-in: the record was made by a server that
/// had it, and stays owed until one with Supabase runs again. Run at start
/// and every sweep.
pub async fn finish_sign_in_deletions(
    admission: &Admission,
    supabase: Option<&crate::supabase::Supabase>,
) {
    let owed = admission.owed_sign_ins();
    let Some(supabase) = supabase else {
        if !owed.is_empty() {
            tracing::warn!(
                owed = owed.len(),
                "deleted accounts still owe their sign-in at Supabase, and this server has no Supabase; start it with Supabase to finish them"
            );
        }
        return;
    };
    for user in owed {
        match supabase.delete_user(&user).await {
            Ok(()) => {
                admission.sign_in_deleted(&user);
                tracing::info!("finished deleting an account at Supabase");
            }
            Err(e) => tracing::warn!(
                error = %e,
                "could not delete a deleted account's sign-in at Supabase; the next sweep retries"
            ),
        }
    }
}

/// Calls [`finish_sign_in_deletions`] now and every `period`.
pub fn spawn_sign_in_sweeper(
    admission: Arc<Admission>,
    supabase: Option<Arc<crate::supabase::Supabase>>,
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
    if state.limits.in_flight(&user) {
        return busy();
    }
    // From the tombstone on, the deletion runs in a task of its own: a
    // client that hangs up drops this handler, and with it anything the
    // handler awaits, which must not cut a started deletion short.
    match tokio::spawn(carry_out(state, user)).await {
        Ok(answer) => answer,
        Err(e) => {
            tracing::error!(error = %e, "an account deletion's task failed; the sweep finishes it");
            error_body(
                StatusCode::INTERNAL_SERVER_ERROR,
                "something went wrong while deleting your account; once started, it finishes on its own within the hour",
            )
            .into_response()
        }
    }
}

fn busy() -> Response {
    error_body(StatusCode::CONFLICT, STILL_RUNNING).into_response()
}

/// Leaves a deletion to the sweep however the request's task ends, a panic
/// included ([`Admission::release`]).
struct Release {
    admission: Arc<Admission>,
    user: String,
}

impl Drop for Release {
    fn drop(&mut self) {
        self.admission.release(&self.user);
    }
}

/// The answer when a deletion could not be taken back
/// ([`Admission::cancel_delete`] answered false): it goes ahead, the
/// sessions end now, and the sweeps finish the rest (202). When the account
/// was busy, its running work may still write files under the deleted
/// folder for a while; the hourly sweep removes them.
fn goes_ahead(state: &AppState, user: &str) -> Response {
    state.sessions.end_user(user);
    let mut answer = session_cookie("", Some(0));
    if answer.status().is_success() {
        *answer.status_mut() = StatusCode::ACCEPTED;
    }
    answer
}

/// Steps 2 to 6 of the module documentation, in their own task.
async fn carry_out(state: AppState, user: String) -> Response {
    let admission = state.registry.admission().clone();
    match admission.begin_delete(&user) {
        Ok(true) => {}
        // Another request is carrying the deletion out; this one leaves it
        // to that one, without a `Release` that would end it early.
        Ok(false) => {
            return error_body(
                StatusCode::CONFLICT,
                "your account is already being deleted",
            )
            .into_response();
        }
        Err(e) => {
            tracing::error!(error = %e, "could not write a deletion tombstone");
            return error_body(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not delete your account",
            )
            .into_response();
        }
    }
    let _release = Release {
        admission: admission.clone(),
        user: user.clone(),
    };
    // A download holds no lease, so settling does not wait for it: it is
    // stopped (#1389).
    state.downloads.stop(&user);
    // The tombstone keeps any new request out; one the page already has in
    // flight (a view save, a read) is waited for, briefly, rather than
    // refused (#1336).
    state.registry.settle(&user, |_| true).await;
    // An upload or turn admitted just before the tombstone holds a lease or
    // a slot; either way the account is left as it was.
    if state.registry.remove(&user).is_err() || state.limits.in_flight(&user) {
        return if admission.cancel_delete(&user) {
            busy()
        } else {
            goes_ahead(&state, &user)
        };
    }
    if let Some(supabase) = &state.supabase {
        if let Err(e) = supabase.delete_user(&user).await {
            tracing::warn!(error = %e, "could not delete a user at Supabase");
            return if admission.cancel_delete(&user) {
                error_body(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "could not delete your account just now; nothing was deleted, try again shortly",
                )
                .into_response()
            } else {
                goes_ahead(&state, &user)
            };
        }
    }
    // Deleted at Supabase, or this server signs no one in through Supabase
    // and the user has no record there to owe.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A second deletion while one is carried out changes nothing, so its
    /// end can't hand the first to the sweep or take its tombstone back.
    #[test]
    fn a_second_deletion_leaves_the_first_alone() {
        let admission = Admission::open();
        assert!(admission.begin_delete("ann").expect("tombstone"));
        assert!(!admission.begin_delete("ann").expect("no change"));
        assert!(admission.owed_sign_ins().is_empty(), "still in progress");
        admission.release("ann");
        assert_eq!(admission.owed_sign_ins(), vec!["ann".to_owned()]);
        assert!(admission.begin_delete("ann").expect("the sweep's turn"));
    }

    /// A deletion task that panics hands the deletion to the sweep instead
    /// of leaving it "in progress" until the next start.
    #[tokio::test]
    async fn a_deletion_task_that_panics_leaves_the_deletion_to_the_sweep() {
        let admission = Arc::new(Admission::open());
        admission.begin_delete("ann").expect("tombstone");
        assert!(admission.owed_sign_ins().is_empty());
        let task = {
            let admission = admission.clone();
            tokio::spawn(async move {
                let _release = Release {
                    admission,
                    user: "ann".into(),
                };
                panic!("a bug halfway through a deletion");
            })
        };
        assert!(task.await.is_err());
        assert_eq!(admission.owed_sign_ins(), vec!["ann".to_owned()]);
    }
}
