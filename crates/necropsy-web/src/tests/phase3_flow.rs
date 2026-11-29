// SPDX-License-Identifier: AGPL-3.0-or-later
//! Write-ups of closed dailies, the sitemap, and the daily email.

use super::*;

#[tokio::test]
async fn a_daily_gets_a_public_write_up_once_it_has_closed() {
    // On 2026-11-28 the dailies up to the 26th have closed everywhere; the
    // 28th (peanuts) is today's, and the 27th is still someone's today.
    let s = site_on("2026-11-28").await;
    let r = s.get("/writeups/iloveyou-attachment", None).await;
    assert_eq!(r.status, StatusCode::OK);
    for want in [
        "<title>ILOVEYOU: patient zero write-up: ILOVEYOU worm, email log analysis · necropsy</title>",
        r#"<meta property="og:type" content="article">"#,
        r#"<link rel="canonical" href="https://example.test/writeups/iloveyou-attachment">"#,
        r#"<script type="application/ld+json">"#,
        r#""@type":"Article""#,
        r#""datePublished":"2026-11-26T12:00:00Z""#,
        "How necropsy daily #",
        "The solution",
        // It names Learn modules, which it links.
        "/learn/",
    ] {
        assert!(r.body.contains(want), "{want}");
    }
    // Not before it closes, and never for a puzzle that is not a daily.
    for id in ["peanuts", "c2-gate", "intro-log", "nope"] {
        assert_eq!(
            s.get(&format!("/writeups/{id}"), None).await.status,
            StatusCode::NOT_FOUND,
            "{id}"
        );
    }
    let list = s.get("/writeups", None).await.body;
    assert!(list.contains("/writeups/iloveyou-dropped") && !list.contains("/writeups/peanuts"));
    // The closed puzzle's page links to it; today's does not.
    assert!(s
        .get("/p/iloveyou-attachment", None)
        .await
        .body
        .contains("Read the write-up"));
    assert!(!s
        .get("/p/peanuts", None)
        .await
        .body
        .contains("Read the write-up"));
    // A Learn module it is a worked example for links to it.
    let module = s.get("/learn/encodings", None).await.body;
    assert!(
        module.contains(r#"href="/writeups/iloveyou-attachment""#),
        "{module}"
    );
}

#[tokio::test]
async fn the_sitemap_lists_public_pages_and_closed_write_ups_only() {
    let s = site_on("2026-11-28").await;
    let r = s.get("/sitemap.xml", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.headers[header::CONTENT_TYPE],
        "application/xml; charset=utf-8"
    );
    for want in [
        "<loc>https://example.test/</loc>",
        "<loc>https://example.test/writeups</loc>",
        "<loc>https://example.test/writeups/iloveyou-payload</loc><lastmod>2026-11-27</lastmod>",
        "<loc>https://example.test/learn/",
    ] {
        assert!(r.body.contains(want), "{want}");
    }
    assert!(!r.body.contains("/writeups/peanuts") && !r.body.contains("/p/"));
    let robots = s.get("/robots.txt", None).await.body;
    assert!(robots.contains("Sitemap: https://example.test/sitemap.xml"));
    assert!(robots.contains("Disallow: /admin") && robots.contains("Disallow: /api/"));
}

async fn uid(s: &Site, name: &str) -> i64 {
    let name = name.to_owned();
    s.state
        .db
        .run(move |c| {
            c.query_row("SELECT id FROM users WHERE username = ?1", [name], |r| {
                r.get(0)
            })
        })
        .await
        .unwrap()
}

fn daily_mails(s: &Site) -> Vec<crate::mail::Mail> {
    s.mail
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m.subject.starts_with("Today's puzzle is live"))
        .cloned()
        .collect()
}

#[tokio::test]
async fn the_daily_email_goes_once_at_local_midnight_and_unsubscribes_in_one_click() {
    // Noon UTC on the 28th: peanuts is out, and the 28th has begun everywhere
    // but UTC-12 to UTC-13.
    let s = site_on("2026-11-28").await;
    s.register_verified("una", "una@example.org").await;
    s.register_verified("vic", "vic@example.org").await;
    let una = s.login_cookie("una").await;
    let page = s
        .post("/account/daily-email", &[("on", "1")], Some(&una))
        .await;
    assert!(
        page.body.contains("The daily email is on."),
        "{}",
        page.body
    );
    assert!(page.body.contains("Turn it off"));

    assert_eq!(
        crate::daily_email::send_due(&s.state).await,
        1,
        "only una opted in"
    );
    let mails = daily_mails(&s);
    assert_eq!(mails.len(), 1);
    let m = &mails[0];
    assert_eq!(m.to, "una@example.org");
    assert_eq!(m.subject, "Today's puzzle is live: Peanuts");
    let unsub = m.list_unsubscribe.clone().expect("List-Unsubscribe");
    assert!(m.body.contains(&unsub));
    // Not twice for the same day.
    assert_eq!(crate::daily_email::send_due(&s.state).await, 0);

    // The link opens a page with a button; opening it changes nothing.
    let path = unsub.strip_prefix(ORIGIN).unwrap().to_owned();
    let get = s.get(&path, None).await;
    assert_eq!(get.status, StatusCode::OK);
    let id = uid(&s, "una").await;
    assert!(s.state.db.daily_email_of(id).await.unwrap());
    // A wrong token is refused, for this user and for another.
    let bad = path.replace("&t=", "&t=0");
    assert_eq!(s.post(&bad, &[], None).await.status, StatusCode::NOT_FOUND);
    let other = path.replace(&format!("u={id}"), &format!("u={}", id + 1));
    assert_eq!(
        s.post(&other, &[], None).await.status,
        StatusCode::NOT_FOUND
    );
    // The one-click POST (what mail clients send) turns it off.
    let r = s
        .post(&path, &[("List-Unsubscribe", "One-Click")], None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!s.state.db.daily_email_of(id).await.unwrap());
}

async fn with_cap(s: Site, cap: usize) -> Site {
    let Site { app, state, mail } = s;
    drop(app);
    let mut st = Arc::try_unwrap(state).ok().expect("state is shared");
    st.daily_email_per_hour = cap;
    let state = Arc::new(st);
    Site {
        app: router(state.clone()),
        state,
        mail,
    }
}

#[tokio::test]
async fn the_daily_email_keeps_to_its_hourly_cap_and_skips_who_did_not_ask() {
    let s = with_cap(site_on("2026-11-28").await, 1).await;
    for name in ["wes", "xia"] {
        s.register_verified(name, &format!("{name}@example.org"))
            .await;
        let id = uid(&s, name).await;
        s.state.db.daily_email_set(id, true, 0).await.unwrap();
    }
    s.register_verified("zed", "zed@example.org").await;
    assert_eq!(crate::daily_email::send_due(&s.state).await, 1);
    // The cap holds for the hour, and the other player is still due: not
    // marked as sent.
    assert_eq!(crate::daily_email::send_due(&s.state).await, 0);
    let claimed: i64 = s
        .state
        .db
        .run(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM users WHERE daily_sent_day > 0",
                [],
                |r| r.get(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(claimed, 1);
    assert!(daily_mails(&s).iter().all(|m| m.to != "zed@example.org"));
}

#[tokio::test]
async fn a_solve_records_the_players_timezone_for_the_email() {
    let s = site_on("2026-11-28").await;
    s.register_verified("amy", "amy@example.org").await;
    let id = uid(&s, "amy").await;
    s.state
        .db
        .record_solve(id, "intro-log".into(), 10, 0, 330, false)
        .await
        .unwrap();
    let tz: i64 = s
        .state
        .db
        .run(move |c| c.query_row("SELECT tz_min FROM users WHERE id = ?1", [id], |r| r.get(0)))
        .await
        .unwrap();
    assert_eq!(tz, 330);
}
