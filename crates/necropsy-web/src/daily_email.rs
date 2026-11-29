// SPDX-License-Identifier: AGPL-3.0-or-later
//! The daily email (docs/web.md#daily-email): an opt-in message at each
//! player's local midnight when a new daily is out, with a one-click
//! unsubscribe link and `List-Unsubscribe` header.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Form, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, Mac};
use maud::html;
use rusqlite::params;
use serde::Deserialize;
use sha2::Sha256;

use crate::auth::MaybeUser;
use crate::db::Db;
use crate::pages::{layout, Nav};
use crate::state::AppState;

/// How often the sender looks for players whose midnight has passed.
pub const TICK: Duration = Duration::from_secs(5 * 60);
/// Default most emails sent in an hour (`NECROPSY_DAILY_EMAIL_PER_HOUR`).
pub const DEFAULT_PER_HOUR: usize = 1000;
const LIMIT_KEY: &str = "daily-email";

/// A player who may be due the email.
#[derive(Debug, Clone)]
pub struct Subscriber {
    pub id: i64,
    pub email: String,
    pub tz: i64,
    pub sent_day: i64,
}

/// The player's own calendar day at `now`.
pub fn local_day(now: i64, tz_min: i64) -> i64 {
    (now + tz_min * 60).div_euclid(86_400)
}

/// The day a subscriber is due the email for, if any: their local day, when
/// it is past the last one sent and a daily is released on it.
pub fn due_day(s: &Subscriber, now: i64, released: &dyn Fn(i64) -> bool) -> Option<i64> {
    let day = local_day(now, s.tz);
    (day > s.sent_day && released(day)).then_some(day)
}

/// The unsubscribe token for a user: an HMAC of their id with the server
/// secret, so a link works without signing in and cannot be made for others.
pub fn token(secret: &[u8], user_id: i64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(format!("daily-email-unsubscribe:{user_id}").as_bytes());
    mac.finalize().into_bytes()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn token_ok(secret: &[u8], user_id: i64, t: &str) -> bool {
    let want = token(secret, user_id);
    want.len() == t.len()
        && want
            .bytes()
            .zip(t.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

pub fn unsubscribe_url(state: &AppState, user_id: i64) -> String {
    format!(
        "{}/unsubscribe?u={user_id}&t={}",
        state.base_url,
        token(state.generator.secret(), user_id)
    )
}

impl Db {
    pub async fn daily_email_set(&self, user_id: i64, on: bool, tz: i64) -> rusqlite::Result<()> {
        self.run(move |c| {
            c.execute(
                "UPDATE users SET daily_email = ?2, tz_min = ?3 WHERE id = ?1",
                params![user_id, on, tz],
            )
            .map(|_| ())
        })
        .await
    }

    pub async fn daily_email_of(&self, user_id: i64) -> rusqlite::Result<bool> {
        self.run(move |c| {
            c.query_row(
                "SELECT daily_email FROM users WHERE id = ?1",
                [user_id],
                |r| r.get(0),
            )
        })
        .await
    }

    /// Opted-in, verified, enabled players with an address.
    pub async fn daily_email_subscribers(&self) -> rusqlite::Result<Vec<Subscriber>> {
        self.run(|c| {
            let mut st = c.prepare(
                "SELECT id, email, tz_min, daily_sent_day FROM users
                 WHERE daily_email = 1 AND verified = 1 AND disabled = 0 AND email IS NOT NULL",
            )?;
            let rows = st.query_map([], |r| {
                Ok(Subscriber {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    tz: r.get(2)?,
                    sent_day: r.get(3)?,
                })
            })?;
            rows.collect()
        })
        .await
    }

    /// Claims the send for `day`: true once per player per day, so two runs
    /// never send twice.
    pub async fn daily_email_claim(&self, user_id: i64, day: i64) -> rusqlite::Result<bool> {
        self.run(move |c| {
            Ok(c.execute(
                "UPDATE users SET daily_sent_day = ?2 WHERE id = ?1 AND daily_sent_day < ?2",
                params![user_id, day],
            )? == 1)
        })
        .await
    }
}

/// Sends the email to everyone due it now, up to the hourly cap. Returns how
/// many were sent.
pub async fn send_due(state: &AppState) -> usize {
    if !state.mailer.enabled() {
        return 0;
    }
    let subs = match state.db.daily_email_subscribers().await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("daily email: {e}");
            return 0;
        }
    };
    let t = state.now_secs();
    let daily_on = |day: i64| {
        state
            .all_dailies()
            .into_iter()
            .find(|p| p.pack.meta.release_day() == Some(day))
    };
    let mut sent = 0;
    for s in subs {
        let Some(day) = due_day(&s, t, &|d| daily_on(d).is_some()) else {
            continue;
        };
        if !state.limiter.allow(
            LIMIT_KEY,
            state.daily_email_per_hour,
            Duration::from_secs(3600),
        ) {
            tracing::warn!(
                "daily email: hourly cap of {} reached",
                state.daily_email_per_hour
            );
            break;
        }
        match state.db.daily_email_claim(s.id, day).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                tracing::error!("daily email: {e}");
                continue;
            }
        }
        let Some(p) = daily_on(day) else { continue };
        let unsub = unsubscribe_url(state, s.id);
        let mail = crate::mail::Mail {
            to: s.email,
            subject: format!("Today's puzzle is live: {}", p.pack.meta.title),
            body: format!(
                "{}, {}, is live.\n\n{}/\n\nYou get this email because you turned it on in your account. \
                 Stop it with one click:\n{unsub}\n",
                p.label(),
                p.pack.meta.title,
                state.base_url
            ),
            list_unsubscribe: Some(unsub),
        };
        match state.mailer.send(mail).await {
            Ok(()) => sent += 1,
            Err(e) => tracing::warn!("daily email to user {} failed: {e}", s.id),
        }
    }
    if sent > 0 {
        tracing::info!("daily email: sent {sent}");
    }
    sent
}

pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            send_due(&state).await;
        }
    });
}

#[derive(Deserialize)]
pub struct UnsubQuery {
    u: i64,
    t: String,
}

fn page(state: &AppState, viewer: Option<&crate::db::User>, body: maud::Markup) -> Response {
    layout(
        state,
        viewer,
        "Daily email",
        "Stop the daily email.",
        Nav::None,
        "/unsubscribe",
        html! { section.wrap.page-head { h1 { "Daily email" } } section.wrap.section-tight { div.auth { (body) } } },
    )
    .into_response()
}

/// `GET /unsubscribe?u=&t=`: a page with one button, so link scanners that
/// open the link do not unsubscribe anyone.
pub async fn unsubscribe_get(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
    Query(q): Query<UnsubQuery>,
) -> Response {
    if !token_ok(state.generator.secret(), q.u, &q.t) {
        return StatusCode::NOT_FOUND.into_response();
    }
    page(
        &state,
        viewer.as_ref(),
        html! {
            form method="post" action={"/unsubscribe?u=" (q.u) "&t=" (q.t)} {
                button.button type="submit" { "Stop the daily email" }
            }
        },
    )
}

/// `POST /unsubscribe?u=&t=`: the button, and mail clients' one-click
/// unsubscribe (RFC 8058, body `List-Unsubscribe=One-Click`).
pub async fn unsubscribe_post(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
    Query(q): Query<UnsubQuery>,
) -> Response {
    if !token_ok(state.generator.secret(), q.u, &q.t) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Err(e) = state
        .db
        .run(move |c| c.execute("UPDATE users SET daily_email = 0 WHERE id = ?1", [q.u]))
        .await
    {
        tracing::error!("unsubscribe failed: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    page(
        &state,
        viewer.as_ref(),
        html! { p.form-ok { "The daily email is off. Turn it back on from your account." } },
    )
}

#[derive(Deserialize)]
pub struct ToggleForm {
    on: String,
}

/// `POST /account/daily-email`: `on` is `1` or `0`. Also records the
/// player's current timezone.
pub async fn toggle(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
    Form(f): Form<ToggleForm>,
) -> Response {
    let Some(user) = viewer else {
        return axum::response::Redirect::to("/login").into_response();
    };
    let on = f.on == "1";
    if let Err(e) = state
        .db
        .daily_email_set(user.id, on, crate::state::client_tz_min())
        .await
    {
        tracing::error!("daily email setting failed: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let text = if on {
        "The daily email is on. It comes at midnight in your timezone when a new daily is out."
    } else {
        "The daily email is off."
    };
    crate::accounts::account_page(&state, &user, Some((true, text)), StatusCode::OK).await
}

/// The account page's section.
pub async fn account_section(state: &AppState, user: &crate::db::User) -> maud::Markup {
    if !state.mailer.enabled() || user.is_admin {
        return html! {};
    }
    let on = state.db.daily_email_of(user.id).await.unwrap_or(false);
    html! {
        h2 { "Daily email" }
        p.muted {
            @if on { "On: an email at midnight in your timezone when a new daily is out." }
            @else { "Off. When on, you get an email at midnight in your timezone when a new daily is out." }
        }
        form method="post" action="/account/daily-email" {
            input type="hidden" name="on" value=(if on { "0" } else { "1" });
            button.button.button-quiet type="submit" { @if on { "Turn it off" } @else { "Turn it on" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(tz: i64, sent: i64) -> Subscriber {
        Subscriber {
            id: 1,
            email: "a@example.org".into(),
            tz,
            sent_day: sent,
        }
    }

    #[test]
    fn due_at_local_midnight_once_and_only_on_a_release_day() {
        let day = 20_000;
        let released = |d: i64| d == day;
        // 23:59 UTC the day before: due in UTC+1, not yet in UTC or UTC-5.
        let t = day * 86_400 - 60;
        assert_eq!(due_day(&sub(60, 0), t, &released), Some(day));
        assert_eq!(due_day(&sub(0, 0), t, &released), None);
        assert_eq!(due_day(&sub(-300, 0), t, &released), None);
        // Five hours later, UTC-5's midnight has passed.
        assert_eq!(
            due_day(&sub(-300, 0), t + 5 * 3600 + 60, &released),
            Some(day)
        );
        // Sent already for that day: not again.
        assert_eq!(due_day(&sub(60, day), t, &released), None);
        // No daily that day: nothing.
        assert_eq!(due_day(&sub(60, 0), t + 86_400, &released), None);
    }

    #[test]
    fn tokens_are_per_user_and_checked_in_full() {
        let k = b"secret-secret-secret-secret-secret";
        let a = token(k, 1);
        assert_eq!(a.len(), 32);
        assert_ne!(a, token(k, 2));
        assert_ne!(a, token(b"another-secret-another-secret-123", 1));
        assert!(token_ok(k, 1, &a));
        assert!(!token_ok(k, 2, &a));
        assert!(!token_ok(k, 1, &a[..31]));
        assert!(!token_ok(k, 1, ""));
    }
}
