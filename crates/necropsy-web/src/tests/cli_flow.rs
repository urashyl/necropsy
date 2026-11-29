// SPDX-License-Identifier: AGPL-3.0-or-later
//! The command-line client against a real site over TCP (docs/cli.md).

use super::*;
use necropsy_cli::{Client, Jar};

/// Serves the site on a free local port; returns its address.
async fn serve(s: &Site) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = s.app.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
    format!("http://{addr}")
}

/// Runs blocking client code off the runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

/// The answer the server holds for a signed-out browser with this anon id.
async fn answer_for_anon(s: &Site, pack: &str, anon: &str) -> String {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        format!("necropsy_anon={anon}").parse().unwrap(),
    );
    let p = &s.state.get(pack).unwrap().pack;
    let (seeds, _) = crate::generated::seeds_for(&s.state, None, &headers, p, false).await;
    s.state
        .generator
        .output(&s.state, p, &seeds[0])
        .await
        .unwrap()
        .output
        .answer
        .clone()
}

#[tokio::test]
async fn the_client_plays_a_generated_daily_with_its_own_files() {
    // kerberoast is a generated daily dated 2026-12-04.
    let s = site_on("2026-12-04").await;
    let addr = serve(&s).await;
    let site = addr.clone();
    let dir = std::env::temp_dir().join(format!("necropsy-cli-flow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.clone();
    let (today, p, saved, jar) = blocking(move || {
        let mut c = Client::new(&site, Jar::default(), 0);
        let list = c.puzzles().unwrap();
        let p = c.puzzle("kerberoast").unwrap();
        let saved = c.download(&p, &d).unwrap();
        (list.today, p, saved, c.jar.clone())
    })
    .await;
    assert_eq!(today.as_deref(), Some("kerberoast"));
    assert!(p.summary.generated && p.hints > 0);
    assert_eq!(p.files[0].path, "4769.csv");
    let csv = std::fs::read(dir.join("4769.csv")).unwrap();
    assert_eq!(necropsy_pack::seal::sha256_hex(&csv), p.files[0].sha256);
    assert!(saved.iter().any(|f| f.ends_with("brief.md")));
    let anon = jar
        .0
        .get("necropsy_anon")
        .cloned()
        .expect("an anon id was kept");

    // Its answer is this player's: the same anon id, files and answer.
    let answer = answer_for_anon(&s, "kerberoast", &anon).await;
    let site = addr.clone();
    let (wrong, right) = blocking(move || {
        let mut c = Client::new(&site, jar, 0);
        (
            c.answer("kerberoast", "nobody").unwrap(),
            c.answer("kerberoast", &answer).unwrap(),
        )
    })
    .await;
    assert!(!wrong.correct && wrong.explainer_html.is_none());
    assert!(right.correct && right.explainer_html.is_some());

    // A file that does not match its listed SHA-256 is refused, and not saved.
    let d = dir.join("tampered");
    let site = addr.clone();
    let mut bad = p.clone();
    bad.files[0].sha256 = "0".repeat(64);
    let err = blocking(move || Client::new(&site, Jar::default(), 0).download(&bad, &d))
        .await
        .unwrap_err();
    assert!(err.contains("does not match"), "{err}");
    assert!(!dir.join("tampered/4769.csv").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Makes a sign-in code on the site, as the player does in the browser.
async fn cli_code(s: &Site, cookie: &str) -> String {
    let r = s.post("/cli/login", &[], Some(cookie)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    r.body
        .split(r#"<code id="cli-code">"#)
        .nth(1)
        .unwrap()
        .split('<')
        .next()
        .unwrap()
        .to_owned()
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

#[tokio::test]
async fn the_client_signs_in_with_a_code_made_on_the_site_never_a_password() {
    let s = site_on("2026-11-28").await;
    let addr = serve(&s).await;
    s.register_verified("cli", "cli@example.org").await;
    let browser = s.login_cookie("cli").await;

    // The page: sign in first; then a button, and the button needs a session.
    assert!(s
        .get("/cli/login", None)
        .await
        .body
        .contains(r#"href="/login""#));
    assert!(s
        .get("/cli/login", Some(&browser))
        .await
        .body
        .contains("Make a sign-in code"));
    let anon = s.post("/cli/login", &[], None).await;
    assert_eq!(anon.headers.get(header::LOCATION).unwrap(), "/login");

    let code = cli_code(&s, &browser).await;
    assert_eq!(code.len(), 39, "{code}"); // 32 hex digits in groups of four
    let mails_before = s.mail_count();
    let site = addr.clone();
    let shown = code.clone();
    let (url, who, again, after) = blocking(move || {
        let mut c = Client::new(&site, Jar::default(), 0);
        let url = c.login_url();
        // Pasted with stray spaces and capitals, it still works.
        let who = c
            .exchange_code(&format!("  {}\n", shown.to_uppercase()))
            .unwrap();
        let me = c.me().unwrap().0;
        assert_eq!(me.as_deref(), Some("cli"));
        // Once only.
        let again = Client::new(&site, Jar::default(), 0).exchange_code(&shown);
        c.logout().unwrap();
        (url, who, again, c.me().unwrap().0)
    })
    .await;
    assert_eq!(url, format!("{addr}/cli/login"));
    assert_eq!(who, "cli");
    assert!(again.unwrap_err().contains("wrong, used or expired"));
    assert_eq!(after, None);
    let mails = s.mail.lock().unwrap()[mails_before..].to_vec();
    assert!(
        mails
            .iter()
            .any(|m| m.to == "cli@example.org"
                && m.subject.contains("command-line client signed in")),
        "the player is told"
    );

    // Expired, wrong, or for a disabled account: refused.
    let old = cli_code(&s, &browser).await;
    s.state
        .db
        .run(|c| c.execute("UPDATE cli_codes SET expires_at = 1", []))
        .await
        .unwrap();
    let late = cli_code(&s, &browser).await;
    let id = uid(&s, "cli").await;
    s.state
        .db
        .run(move |c| c.execute("UPDATE users SET disabled = 1 WHERE id = ?1", [id]))
        .await
        .unwrap();
    let site = addr.clone();
    let (expired, wrong, disabled) = blocking(move || {
        let mut c = Client::new(&site, Jar::default(), 0);
        (
            c.exchange_code(&old),
            c.exchange_code("0000-0000-0000-0000-0000-0000-0000-0000"),
            c.exchange_code(&late),
        )
    })
    .await;
    for r in [expired, wrong, disabled] {
        assert!(r.unwrap_err().contains("wrong, used or expired"));
    }
}

#[tokio::test]
async fn code_exchanges_are_rate_limited_per_address() {
    let s = site_on("2026-11-28").await;
    let addr = serve(&s).await;
    let errors = blocking(move || {
        let mut c = Client::new(&addr, Jar::default(), 0);
        (0..crate::cli_login::EXCHANGE_MAX + 1)
            .map(|_| {
                c.exchange_code("ffff-ffff-ffff-ffff-ffff-ffff-ffff-ffff")
                    .unwrap_err()
            })
            .collect::<Vec<_>>()
    })
    .await;
    assert!(errors[..crate::cli_login::EXCHANGE_MAX]
        .iter()
        .all(|e| e.contains("wrong")));
    assert!(
        errors.last().unwrap().contains("Too many tries"),
        "{errors:?}"
    );
}

#[tokio::test]
async fn the_site_serves_the_installer() {
    let s = site_on("2026-11-28").await;
    let r = s.get("/install.sh", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.headers[header::CONTENT_TYPE],
        "text/x-shellscript; charset=utf-8"
    );
    let on_disk =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../install.sh")).unwrap();
    assert_eq!(r.body, on_disk);
    assert!(r.body.starts_with("#!/bin/sh"));
}

#[tokio::test]
async fn the_client_starts_and_stops_a_live_instance() {
    let s = live_site_on("2026-11-27").await;
    let addr = serve(&s).await;
    s.register_verified("liv", "liv@example.org").await;
    let browser = s.login_cookie("liv").await;
    let code = cli_code(&s, &browser).await;
    let (anon, started, stopped) = blocking(move || {
        let mut c = Client::new(&addr, Jar::default(), 0);
        let anon = c.instance("c2-gate", Some("start"));
        c.exchange_code(&code).unwrap();
        let started = c.instance("c2-gate", Some("start")).unwrap();
        let stopped = c.instance("c2-gate", Some("stop")).unwrap();
        (anon, started, stopped)
    })
    .await;
    assert!(anon.unwrap_err().contains("sign in"));
    assert!(started.active && started.url.is_some_and(|u| u.contains(LIVE_DOMAIN)));
    assert!(!stopped.active);
}

#[tokio::test]
async fn the_api_shows_only_what_a_page_would() {
    // 2026-11-26: peanuts (the 28th) is not out yet.
    let s = site_on("2026-11-26").await;
    let list = s.get("/api/puzzles", None).await.body;
    assert!(
        list.contains(r#""id":"iloveyou-payload""#) && !list.contains("peanuts"),
        "{list}"
    );
    assert!(list.contains(r#""today":"iloveyou-payload""#), "{list}");
    assert_eq!(
        s.get("/api/p/peanuts", None).await.status,
        StatusCode::NOT_FOUND
    );
    let p = s.get("/api/p/iloveyou-payload", None).await.body;
    let v: serde_json::Value = serde_json::from_str(&p).unwrap();
    assert!(v["brief_md"].as_str().is_some_and(|b| !b.is_empty()));
    // No answer, explainer or hint text: those are not on the page either.
    for key in [
        "answer",
        "answer_hash",
        "explainer_html",
        "explainer_md",
        "texts",
    ] {
        assert!(v.get(key).is_none(), "{key}");
    }
    assert!(v["files"][0]["url"]
        .as_str()
        .unwrap()
        .starts_with("/p/iloveyou-payload/files/"));
    assert_eq!(v["files"][0]["sha256"].as_str().unwrap().len(), 64);
}
