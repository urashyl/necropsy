// SPDX-License-Identifier: AGPL-3.0-or-later
//! The command-line client against a real site over TCP (docs/cli.md).

use super::*;
use necropsy_cli::{Client, Jar, Login};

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

#[tokio::test]
async fn the_client_signs_in_with_a_password_and_a_second_step() {
    let s = site_on("2026-11-28").await;
    let addr = serve(&s).await;
    s.register_verified("cli", "cli@example.org").await;
    let site = addr.clone();
    let (wrong, who, after) = blocking(move || {
        let mut c = Client::new(&site, Jar::default(), 0);
        let wrong = c.login("cli", "not the password");
        assert_eq!(c.login("cli", PASSWORD).unwrap(), Login::Done);
        let who = c.me().unwrap().0;
        c.logout().unwrap();
        (wrong, who, c.me().unwrap().0)
    })
    .await;
    assert!(wrong.is_err());
    assert_eq!(who.as_deref(), Some("cli"));
    assert_eq!(after, None);

    // With emailed codes on, the password leads to a code, then a session.
    let id: i64 = s
        .state
        .db
        .run(|c| {
            c.query_row("SELECT id FROM users WHERE username = 'cli'", [], |r| {
                r.get(0)
            })
        })
        .await
        .unwrap();
    s.state.db.mfa_email_set(id, true).await.unwrap();
    let site = addr.clone();
    let mut c = blocking(move || {
        let mut c = Client::new(&site, Jar::default(), 0);
        assert_eq!(c.login("cli", PASSWORD).unwrap(), Login::NeedCode);
        c.login_email_code().unwrap();
        c
    })
    .await;
    let code = {
        let mail = s.mail.lock().unwrap();
        let body = &mail
            .iter()
            .rev()
            .find(|m| m.body.contains("login code is"))
            .unwrap()
            .body;
        body.split("login code is ").nth(1).unwrap()[..6].to_owned()
    };
    let who = blocking(move || {
        let wrong = if code == "000000" { "111111" } else { "000000" };
        assert!(c.login_code(wrong).is_err());
        c.login_code(&code).unwrap();
        c.me().unwrap().0
    })
    .await;
    assert_eq!(who.as_deref(), Some("cli"));
}

#[tokio::test]
async fn the_client_starts_and_stops_a_live_instance() {
    let s = live_site_on("2026-11-27").await;
    let addr = serve(&s).await;
    s.register_verified("liv", "liv@example.org").await;
    let (anon, started, stopped) = blocking(move || {
        let mut c = Client::new(&addr, Jar::default(), 0);
        let anon = c.instance("c2-gate", Some("start"));
        assert_eq!(c.login("liv", PASSWORD).unwrap(), Login::Done);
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
