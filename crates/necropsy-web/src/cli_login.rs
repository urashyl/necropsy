// SPDX-License-Identifier: AGPL-3.0-or-later
//! Signing in the command-line client without a password (docs/cli.md#signing-in).
//!
//! The client never sees a password: `necropsy login` sends the player to
//! `/cli/login`, where, signed in as usual (two-step verification included),
//! they press a button and get a one-time code. They paste it into the
//! terminal, and the client trades it at `/api/cli/token` for a session of
//! its own. A code works once, for 10 minutes; only its hash is stored; the
//! exchange is rate limited per address, and the player is emailed when it
//! happens. So the client adds nothing to guess at but 128-bit codes.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use maud::html;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;

use crate::auth::{new_token, token_hash, ClientIp, MaybeUser};
use crate::db::{now, Db};
use crate::pages::{layout, Nav};
use crate::state::AppState;

/// How long a code works.
pub const CODE_TTL_SECS: i64 = 10 * 60;
/// Exchanges one address may try in [`EXCHANGE_WINDOW`].
pub const EXCHANGE_MAX: usize = 10;
pub const EXCHANGE_WINDOW: Duration = Duration::from_secs(10 * 60);

/// A code as typed or pasted, without the dashes and spaces it is shown with.
pub fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A new code: 128 random bits as 32 hex digits, shown in groups of four.
fn new_code() -> (String, String) {
    let raw = new_token()[..32].to_owned();
    let shown = raw
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("hex"))
        .collect::<Vec<_>>()
        .join("-");
    (raw, shown)
}

impl Db {
    pub async fn cli_code_put(&self, user_id: i64, hash: String) -> rusqlite::Result<()> {
        self.run(move |c| {
            c.execute(
                "INSERT INTO cli_codes (code_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
                params![hash, user_id, now() + CODE_TTL_SECS],
            )
            .map(|_| ())
        })
        .await
    }

    /// Spends a code: the user it was made for, if it is unexpired. A code is
    /// gone after this whether or not it worked.
    pub async fn cli_code_take(&self, hash: String) -> rusqlite::Result<Option<i64>> {
        self.run(move |c| {
            let tx = c.transaction()?;
            let row: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT user_id, expires_at FROM cli_codes WHERE code_hash = ?1",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            tx.execute("DELETE FROM cli_codes WHERE code_hash = ?1", [&hash])?;
            tx.commit()?;
            Ok(row.filter(|(_, exp)| *exp > now()).map(|(u, _)| u))
        })
        .await
    }
}

fn page(state: &AppState, viewer: Option<&crate::db::User>, body: maud::Markup) -> Response {
    layout(
        state,
        viewer,
        "Sign in the command-line client",
        "Sign in the necropsy command-line client.",
        Nav::Account,
        "/cli/login",
        html! {
            section.wrap.page-head { h1 { "Sign in the command-line client" } }
            section.wrap.section-tight { div.auth { (body) } }
        },
    )
    .into_response()
}

/// `GET /cli/login`: sign in first, then a button that makes a code.
pub async fn page_get(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
) -> Response {
    let body = match &viewer {
        None => html! {
            p { "Sign in here first, then come back to this page." }
            p.auth-links { a href="/login" { "Sign in" } }
        },
        Some(u) => html! {
            p { "This gives the " code { "necropsy" } " command a session as " strong { (u.username) } ". Do it only for a terminal you are using." }
            form method="post" action="/cli/login" {
                button.button type="submit" { "Make a sign-in code" }
            }
        },
    };
    page(&state, viewer.as_ref(), body)
}

/// `POST /cli/login`: makes a one-time code for the signed-in player.
pub async fn page_post(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
) -> Response {
    let Some(user) = viewer else {
        return Redirect::to("/login").into_response();
    };
    let (raw, shown) = new_code();
    if let Err(e) = state.db.cli_code_put(user.id, token_hash(&raw)).await {
        tracing::error!("storing a CLI code failed: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let body = html! {
        p { "Paste this into the terminal. It works once, for 10 minutes." }
        p.cli-code { code #cli-code { (shown) } }
        p.muted { "Nobody from necropsy will ask you for it." }
    };
    let mut res = page(&state, Some(&user), body);
    // The code is on this page only: keep it out of caches and history.
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().expect("valid"));
    res
}

#[derive(Deserialize)]
pub struct TokenReq {
    code: String,
}

/// `POST /api/cli/token`: `{"code": "..."}` for a session cookie and
/// `{"username": "..."}`.
pub async fn token(
    State(state): State<Arc<AppState>>,
    ClientIp(ip): ClientIp,
    Json(req): Json<TokenReq>,
) -> Response {
    if !state
        .limiter
        .allow(&format!("cli-token:{ip}"), EXCHANGE_MAX, EXCHANGE_WINDOW)
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many tries. Wait ten minutes and make a new code.",
        )
            .into_response();
    }
    let code = normalize(&req.code);
    let refused = (
        StatusCode::BAD_REQUEST,
        "That code is wrong, used or expired. Make a new one at /cli/login.",
    );
    if code.len() != 32 {
        return refused.into_response();
    }
    let user = match state.db.cli_code_take(token_hash(&code)).await {
        Ok(Some(id)) => state.db.user_by_id(id).await.ok().flatten(),
        Ok(None) => None,
        Err(e) => {
            tracing::error!("taking a CLI code failed: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let Some(user) = user.filter(|u| u.verified && !u.disabled) else {
        return refused.into_response();
    };
    let Ok(cookie) = crate::accounts::start_session(&state, user.id).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    tracing::info!("command-line client signed in for user {}", user.id);
    crate::accounts::notify(
        &state,
        user.id,
        "The necropsy command-line client signed in",
        format!(
            "The necropsy command-line client signed in to your account ({}) with a code made at {}/cli/login.\n\n\
             If that was not you, change your password: that ends every session.",
            user.username, state.base_url
        ),
    )
    .await;
    (
        [(header::SET_COOKIE, cookie)],
        Json(serde_json::json!({ "username": user.username })),
    )
        .into_response()
}

/// `GET /install.sh`: the client's installer (docs/cli.md#installing), so
/// `curl -fsSL https://<site>/install.sh | sh` works.
pub async fn install_sh() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8"),
            (header::CACHE_CONTROL, "max-age=300"),
        ],
        INSTALL_SH,
    )
        .into_response()
}

pub const INSTALL_SH: &str = include_str!("../../../install.sh");
