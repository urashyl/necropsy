// SPDX-License-Identifier: AGPL-3.0-or-later
//! The JSON the command-line client reads (docs/cli.md): the puzzles a viewer
//! can play, and one puzzle's brief and files. Everything here is also on the
//! puzzle pages; nothing is shown that a page would not show.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use necropsy_pack::Track;
use serde_json::json;

use crate::auth::MaybeUser;
use crate::pages::{viewer_files, with_cookie, ViewerFiles};
use crate::state::{AppState, RenderedPack};

fn track(rp: &RenderedPack) -> &'static str {
    match rp.pack.meta.track {
        Track::Intro => "intro",
        Track::Daily => "daily",
        Track::Library => "library",
    }
}

fn summary(state: &AppState, rp: &RenderedPack) -> serde_json::Value {
    let m = &rp.pack.meta;
    json!({
        "id": m.id,
        "track": track(rp),
        "number": m.number,
        "title": m.title,
        "date": m.date,
        "difficulty": m.difficulty,
        "tags": m.tags,
        "live": rp.pack.is_live(),
        "generated": rp.pack.is_generated(),
        "today": state.is_today(rp),
    })
}

/// `GET /api/puzzles`: every puzzle the viewer can play now, by track and
/// number, and today's daily (in the viewer's timezone).
pub async fn puzzles(State(state): State<Arc<AppState>>) -> Response {
    let mut list: Vec<&RenderedPack> = state
        .visible_ids()
        .iter()
        .filter_map(|id| state.get(id))
        .collect();
    list.sort_by_key(|p| (track(p), p.pack.meta.number));
    Json(json!({
        "today": state.today_daily().map(|p| p.pack.meta.id.clone()),
        "puzzles": list.iter().map(|p| summary(&state, p)).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// `GET /api/p/{id}`: a puzzle's brief (Markdown), hint count and files with
/// their size and SHA-256. A generated puzzle's files are the asker's own, so
/// a signed-out asker gets the same `necropsy_anon` cookie as on the page.
/// Addresses are paths on the site asked.
pub async fn puzzle(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(rp) = state.get(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (files, cookie) = viewer_files(&state, viewer.as_ref(), &headers, rp).await;
    let raw: &[necropsy_pack::PackFile] = match &files {
        ViewerFiles::Pack(_) => &rp.pack.files,
        ViewerFiles::Generated(g) => &g.output.files,
        ViewerFiles::Failed => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "The files could not be made. Try again in a minute.",
            )
                .into_response()
        }
    };
    let files: Vec<serde_json::Value> = raw
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "size": f.data.len(),
                "kind": crate::workspace::file_kind(&f.path, f.text().is_some()),
                "sha256": necropsy_pack::seal::sha256_hex(&f.data),
                "url": format!("/p/{}/files/{}", id, f.path),
            })
        })
        .collect();
    let mut v = summary(&state, rp);
    let o = v.as_object_mut().expect("an object");
    o.insert("brief_md".into(), json!(rp.pack.brief_md));
    o.insert("hints".into(), json!(rp.pack.meta.hints.len()));
    o.insert("url".into(), json!(format!("/p/{id}")));
    o.insert("workspace_url".into(), json!(format!("/w/{id}")));
    o.insert("files".into(), json!(files));
    with_cookie(Json(v).into_response(), cookie)
}
