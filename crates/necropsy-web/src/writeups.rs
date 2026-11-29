// SPDX-License-Identifier: AGPL-3.0-or-later
//! Public write-ups of closed dailies, the sitemap and robots.txt (docs/web.md).
//!
//! Once a daily has closed everywhere (`AppState::is_closed`), its explainer is
//! no longer a spoiler for anyone's puzzle of the day, so it gets a page of its
//! own at `/writeups/{id}` that search engines may index: a title and lead from
//! the pack's `seo_terms`, Open Graph `article` tags and schema.org `Article`
//! data. Before that the page does not exist.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{html, PreEscaped};

use crate::auth::MaybeUser;
use crate::pages::{layout, layout_full, not_found_page, Head, Nav};
use crate::state::{AppState, RenderedPack};

/// Closed dailies, newest first.
pub fn closed_dailies(state: &AppState) -> Vec<&RenderedPack> {
    let mut list: Vec<&RenderedPack> = state
        .released_dailies()
        .into_iter()
        .filter(|p| state.is_closed(p))
        .collect();
    list.reverse();
    list
}

/// The write-up's title: the puzzle's, then its search terms.
pub fn title_of(rp: &RenderedPack) -> String {
    let m = &rp.pack.meta;
    if m.seo_terms.is_empty() {
        format!("{} write-up", m.title)
    } else {
        format!("{} write-up: {}", m.title, m.seo_terms.join(", "))
    }
}

/// The lead, also the page's description.
pub fn lead_of(rp: &RenderedPack) -> String {
    let m = &rp.pack.meta;
    let date = m.date.as_deref().unwrap_or("");
    if m.seo_terms.is_empty() {
        format!(
            "How necropsy daily #{} ({date}) is solved, step by step.",
            m.number
        )
    } else {
        format!(
            "How necropsy daily #{} ({date}) is solved, step by step: {}.",
            m.number,
            m.seo_terms.join(", ")
        )
    }
}

/// When a daily closed, as an RFC 3339 time.
fn closed_at(rp: &RenderedPack) -> String {
    let day = rp.pack.meta.release_day().unwrap_or(0);
    let t = (day + 1) * 86_400 - crate::state::TZ_MIN * 60;
    let (y, m, d) = necropsy_pack::civil_from_days(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:00Z",
        s / 3600,
        s % 3600 / 60
    )
}

/// schema.org `Article` data, safe inside a `<script>` element.
fn json_ld(state: &AppState, rp: &RenderedPack) -> String {
    let m = &rp.pack.meta;
    let at = closed_at(rp);
    let v = serde_json::json!({
        "@context": "https://schema.org",
        "@type": "Article",
        "headline": title_of(rp),
        "description": lead_of(rp),
        "datePublished": at,
        "dateModified": at,
        "url": format!("{}/writeups/{}", state.base_url, m.id),
        "mainEntityOfPage": format!("{}/writeups/{}", state.base_url, m.id),
        "keywords": m.seo_terms.iter().chain(m.tags.iter()).cloned().collect::<Vec<_>>(),
        "author": { "@type": "Organization", "name": "necropsy", "url": state.base_url },
        "publisher": { "@type": "Organization", "name": "necropsy", "url": state.base_url },
    });
    v.to_string().replace("</", "<\\/")
}

/// `GET /writeups`.
pub async fn index(State(state): State<Arc<AppState>>, MaybeUser(viewer): MaybeUser) -> Response {
    let list = closed_dailies(&state);
    let body = html! {
        section.wrap.page-head {
            h1 { "Write-ups" }
            p.page-lead { "How each past daily is solved. A daily's write-up is published once its date is over in every timezone." }
        }
        section.wrap.section-tight {
            @if list.is_empty() {
                p.muted { "None yet." }
            } @else {
                ul.work-list {
                    @for p in &list {
                        li.work-item {
                            a.work-name href={"/writeups/" (p.pack.meta.id)} {
                                span.num { (p.label()) } " " (p.pack.meta.title)
                            }
                            p.muted {
                                (p.pack.meta.date.as_deref().unwrap_or(""))
                                @if !p.pack.meta.seo_terms.is_empty() { " · " (p.pack.meta.seo_terms.join(", ")) }
                            }
                        }
                    }
                }
            }
        }
    };
    layout(
        &state,
        viewer.as_ref(),
        "Write-ups",
        "How each past necropsy daily puzzle is solved.",
        Nav::Archive,
        "/writeups",
        body,
    )
    .into_response()
}

/// `GET /writeups/{id}`: a closed daily's write-up; not found before it closes.
pub async fn page(
    State(state): State<Arc<AppState>>,
    MaybeUser(viewer): MaybeUser,
    Path(id): Path<String>,
) -> Response {
    let Some(rp) = state.get(&id).filter(|p| state.is_closed(p)) else {
        return not_found_page(&state, viewer.as_ref()).into_response();
    };
    let m = &rp.pack.meta;
    let modules: Vec<&crate::learn::LearnModule> = state
        .learn
        .iter()
        .filter(|l| m.learn.contains(&l.module.meta.id))
        .collect();
    let title = title_of(rp);
    let lead = lead_of(rp);
    let ld = json_ld(&state, rp);
    let discuss = crate::community::discussion_link(&state, rp);
    let body = html! {
        article.writeup {
            section.wrap.page-head {
                p.crumb { a href="/writeups" { "Write-ups" } " · " (rp.label()) " · " (m.date.as_deref().unwrap_or("")) }
                h1 { (title) }
                p.page-lead { (lead) }
                p.muted {
                    "Difficulty " (m.difficulty) " of 5"
                    @if !m.tags.is_empty() { " · " (m.tags.join(", ")) }
                    " · " a href={"/p/" (m.id)} { "Play it" } " (it stays open)"
                }
            }
            section.wrap.section-tight {
                h2 { "The brief" }
                div.prose.brief { (PreEscaped(&rp.brief_html)) }
                h2 { "The solution" }
                @if rp.pack.is_generated() {
                    p.muted { "Every player gets different files and a different answer, so the values below are one player's." }
                }
                div.prose { (PreEscaped(&rp.explainer_html)) }
                @if !modules.is_empty() {
                    h2 { "Learn the techniques" }
                    ul {
                        @for l in &modules {
                            li { a href={"/learn/" (l.module.meta.id)} { (l.module.meta.title) } }
                        }
                    }
                }
                @if let Some(d) = discuss {
                    p { a href=(d) rel="noopener noreferrer" { "Discuss it on Discord" } }
                }
            }
        }
    };
    layout_full(
        &state,
        viewer.as_ref(),
        &title,
        &lead,
        Nav::Archive,
        &format!("/writeups/{}", m.id),
        Head {
            og_type: Some("article"),
            extra: Some(html! {
                meta property="article:published_time" content=(closed_at(rp));
                script type="application/ld+json" { (PreEscaped(ld)) }
            }),
        },
        body,
    )
    .into_response()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `GET /sitemap.xml`: the public pages: the home page, Learn and its
/// modules, the Library, the archive, and the write-ups.
pub async fn sitemap(State(state): State<Arc<AppState>>) -> Response {
    let base = &state.base_url;
    let mut urls: Vec<(String, Option<String>)> =
        ["/", "/learn", "/library", "/archive", "/writeups"]
            .iter()
            .map(|p| (format!("{base}{p}"), None))
            .collect();
    for l in &state.learn {
        urls.push((format!("{base}/learn/{}", l.module.meta.id), None));
    }
    for p in closed_dailies(&state) {
        urls.push((
            format!("{base}/writeups/{}", p.pack.meta.id),
            Some(closed_at(p)[..10].to_owned()),
        ));
    }
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for (loc, lastmod) in urls {
        xml.push_str("  <url><loc>");
        xml.push_str(&xml_escape(&loc));
        xml.push_str("</loc>");
        if let Some(d) = lastmod {
            xml.push_str("<lastmod>");
            xml.push_str(&d);
            xml.push_str("</lastmod>");
        }
        xml.push_str("</url>\n");
    }
    xml.push_str("</urlset>\n");
    (
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

/// `GET /robots.txt`: everything may be crawled but accounts, admin,
/// moderation and the API; the sitemap is named.
pub async fn robots(State(state): State<Arc<AppState>>) -> Response {
    let body = format!(
        "User-agent: *\nDisallow: /api/\nDisallow: /admin\nDisallow: /mod/\nDisallow: /account\nDisallow: /proof/\nDisallow: /card/\nDisallow: /unsubscribe\nSitemap: {}/sitemap.xml\n",
        state.base_url
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}
