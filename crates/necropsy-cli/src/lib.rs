// SPDX-License-Identifier: AGPL-3.0-or-later
//! The necropsy command-line client (docs/cli.md): a client for the site's JSON
//! API, the cookie jar and hint counts it keeps between runs, and the helpers
//! the `necropsy` binary uses to print and save what it gets.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The site played when nothing says otherwise.
pub const DEFAULT_SITE: &str = "https://necropsy.dev";

/// The site to use: `--site`, else `NECROPSY_SITE`, else [`DEFAULT_SITE`].
pub fn resolve_site(flag: Option<&str>, env: Option<String>) -> String {
    flag.map(str::to_owned)
        .or(env)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SITE.to_owned())
        .trim()
        .trim_end_matches('/')
        .to_owned()
}

// ---------------------------------------------------------------- cookies

/// The cookies a site has set: name to value. Attributes are not kept; the
/// jar is per site, and the site's own cookies are all it holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jar(pub BTreeMap<String, String>);

impl Jar {
    /// Applies one `Set-Cookie` header. An empty value, `Max-Age=0` or a past
    /// `Expires` removes the cookie.
    pub fn absorb(&mut self, header: &str) {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else {
            return;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() {
            return;
        }
        let gone = value.is_empty()
            || parts.any(|a| {
                let a = a.trim().to_ascii_lowercase();
                a == "max-age=0"
                    || a.starts_with("max-age=-")
                    || a.contains("expires=thu, 01 jan 1970")
            });
        if gone {
            self.0.remove(name);
        } else {
            self.0.insert(name.to_owned(), value.to_owned());
        }
    }

    /// The `Cookie` header to send, with the viewer's timezone added.
    pub fn header(&self, tz_min: i64) -> String {
        let mut parts: Vec<String> = self
            .0
            .iter()
            .filter(|(k, _)| k.as_str() != "necropsy_tz")
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        parts.push(format!("necropsy_tz={tz_min}"));
        parts.join("; ")
    }
}

// ---------------------------------------------------------------- saved state

/// What the client keeps between runs, per site: its cookies (the session and,
/// signed out, the id that keeps a generated puzzle's files the same), and the
/// hints seen while signed out.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub sites: BTreeMap<String, SiteState>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SiteState {
    #[serde(default)]
    pub cookies: Jar,
    #[serde(default)]
    pub hints: BTreeMap<String, usize>,
}

/// Where the state lives: `NECROPSY_CONFIG_DIR`, else
/// `$XDG_CONFIG_HOME/necropsy`, else `~/.config/necropsy`.
pub fn config_dir() -> PathBuf {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    env("NECROPSY_CONFIG_DIR")
        .or_else(|| env("XDG_CONFIG_HOME").map(|d| d.join("necropsy")))
        .or_else(|| env("HOME").map(|h| h.join(".config/necropsy")))
        .unwrap_or_else(|| PathBuf::from(".necropsy"))
}

impl Store {
    pub fn load(dir: &Path) -> Store {
        std::fs::read(dir.join("state.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Saves to `state.json`, readable by its owner only: it holds the session.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = dir.join("state.json.tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        use std::io::Write;
        f.write_all(&serde_json::to_vec_pretty(self).expect("serializable"))
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        drop(f);
        std::fs::rename(&tmp, dir.join("state.json")).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- timezone

/// The local timezone in minutes ahead of UTC: `NECROPSY_TZ_MIN`, else
/// `date +%z`, else 0. It decides which daily is "today", as in the browser.
pub fn local_tz_min() -> i64 {
    if let Some(v) = std::env::var("NECROPSY_TZ_MIN")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        return v;
    }
    std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| parse_offset(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or(0)
}

/// `+0530` or `-0800` in minutes.
pub fn parse_offset(s: &str) -> Option<i64> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i64 = rest[..2].parse().ok()?;
    let m: i64 = rest[2..].parse().ok()?;
    Some(sign * (h * 60 + m))
}

// ---------------------------------------------------------------- the API's shapes

#[derive(Clone, Debug, Deserialize)]
pub struct Summary {
    pub id: String,
    pub track: String,
    pub number: u32,
    pub title: String,
    #[serde(default)]
    pub date: Option<String>,
    pub difficulty: u8,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub generated: bool,
    #[serde(default)]
    pub today: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Puzzles {
    pub today: Option<String>,
    pub puzzles: Vec<Summary>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
    pub kind: String,
    pub sha256: String,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Puzzle {
    #[serde(flatten)]
    pub summary: Summary,
    pub brief_md: String,
    pub hints: usize,
    pub url: String,
    pub workspace_url: String,
    pub files: Vec<FileInfo>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Answer {
    pub correct: bool,
    #[serde(default)]
    pub explainer_html: Option<String>,
    #[serde(default)]
    pub seconds: Option<i64>,
    #[serde(default)]
    pub hints: Option<i64>,
    #[serde(default)]
    pub attempt: Option<String>,
    #[serde(default)]
    pub proof_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Hints {
    /// Signed in: the server counts them.
    pub user: bool,
    pub hints: usize,
    pub texts: Vec<String>,
    #[serde(default)]
    pub solved: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Instance {
    pub active: bool,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub seconds_left: Option<i64>,
}

/// What a password login asks for next.
#[derive(Debug, PartialEq, Eq)]
pub enum Login {
    Done,
    /// Two-step verification: a code from the app, an emailed code, or a
    /// recovery code.
    NeedCode,
}

// ---------------------------------------------------------------- the client

pub struct Client {
    pub site: String,
    pub jar: Jar,
    pub tz_min: i64,
    agent: ureq::Agent,
}

fn status_error(path: &str, code: u16, res: ureq::Response) -> String {
    let body: String = res
        .into_string()
        .unwrap_or_default()
        .chars()
        .take(300)
        .collect();
    let body = body.trim();
    match code {
        404 => format!("{path}: not found"),
        401 => "sign in first: necropsy login".to_owned(),
        _ if body.starts_with('<') || body.is_empty() => {
            format!("{path}: the site answered {code}")
        }
        _ => format!("{path}: {body}"),
    }
}

impl Client {
    pub fn new(site: &str, jar: Jar, tz_min: i64) -> Client {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(60))
            .redirects(0)
            .user_agent(concat!("necropsy-cli/", env!("CARGO_PKG_VERSION")))
            .try_proxy_from_env(!necropsy_pack::site::is_loopback(site))
            .build();
        Client {
            site: site.trim_end_matches('/').to_owned(),
            jar,
            tz_min,
            agent,
        }
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_owned()
        } else {
            format!("{}{path}", self.site)
        }
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        self.agent
            .request(method, &self.url(path))
            .set("Cookie", &self.jar.header(self.tz_min))
    }

    fn absorb(&mut self, res: &ureq::Response) {
        for h in res.all("set-cookie") {
            self.jar.absorb(h);
        }
    }

    /// Sends and returns the response, 2xx and 3xx alike; 4xx and 5xx are errors.
    fn send(
        &mut self,
        path: &str,
        req: ureq::Request,
        body: Option<Body<'_>>,
    ) -> Result<ureq::Response, String> {
        let r = match body {
            None => req.call(),
            Some(Body::Json(v)) => req.send_json(v),
            Some(Body::Form(f)) => req.send_form(f),
        };
        match r {
            Ok(res) => {
                self.absorb(&res);
                Ok(res)
            }
            Err(ureq::Error::Status(code, res)) => {
                self.absorb(&res);
                Err(status_error(path, code, res))
            }
            Err(e) => Err(format!("cannot reach {}: {e}", self.site)),
        }
    }

    fn json<T: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        path: &str,
        body: Option<Body<'_>>,
    ) -> Result<T, String> {
        let req = self.request(method, path);
        let res = self.send(path, req, body)?;
        res.into_json()
            .map_err(|e| format!("{path}: not the JSON expected: {e}"))
    }

    pub fn puzzles(&mut self) -> Result<Puzzles, String> {
        self.json("GET", "/api/puzzles", None)
    }

    pub fn puzzle(&mut self, id: &str) -> Result<Puzzle, String> {
        check_id(id)?;
        self.json("GET", &format!("/api/p/{id}"), None)
    }

    /// Downloads every file of a puzzle into `dir`, checking each against the
    /// size and SHA-256 the site listed, and writes the brief as `brief.md`.
    pub fn download(&mut self, p: &Puzzle, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let mut written = Vec::new();
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for f in &p.files {
            let rel = safe_path(&f.path)?;
            let req = self.request("GET", &f.url);
            let res = self.send(&f.path, req, None)?;
            let mut bytes = Vec::new();
            use std::io::Read;
            res.into_reader()
                .take(f.size + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("{}: {e}", f.path))?;
            if bytes.len() as u64 != f.size || necropsy_pack::seal::sha256_hex(&bytes) != f.sha256 {
                return Err(format!(
                    "{}: the download does not match the SHA-256 the site listed; nothing was saved for it",
                    f.path
                ));
            }
            let to = dir.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&to, &bytes).map_err(|e| format!("{}: {e}", to.display()))?;
            written.push(to);
        }
        let brief = dir.join("brief.md");
        std::fs::write(
            &brief,
            format!("# {}\n\n{}\n", p.summary.title, p.brief_md.trim()),
        )
        .map_err(|e| format!("{}: {e}", brief.display()))?;
        written.push(brief);
        Ok(written)
    }

    pub fn answer(&mut self, id: &str, answer: &str) -> Result<Answer, String> {
        check_id(id)?;
        self.json(
            "POST",
            &format!("/api/p/{id}/answer"),
            Some(Body::Json(serde_json::json!({ "answer": answer }))),
        )
    }

    /// The hints seen so far (`reveal` false), or one more. `have` is how many
    /// were seen signed out; signed in, the server keeps the count.
    pub fn hints(&mut self, id: &str, have: usize, reveal: bool) -> Result<Hints, String> {
        check_id(id)?;
        let path = format!("/api/p/{id}/{}", if reveal { "hint" } else { "beat" });
        self.json(
            "POST",
            &path,
            Some(Body::Json(serde_json::json!({ "have": have }))),
        )
    }

    /// Signs in with a password.
    pub fn login(&mut self, username: &str, password: &str) -> Result<Login, String> {
        let req = self.request("POST", "/login");
        let res = self.send(
            "/login",
            req,
            Some(Body::Form(&[
                ("username", username),
                ("password", password),
            ])),
        )?;
        match (res.status(), res.header("location")) {
            (303, Some(l)) if l.starts_with("/login/verify") => Ok(Login::NeedCode),
            (303, _) => Ok(Login::Done),
            _ => Err("wrong username or password, or the account is not verified".to_owned()),
        }
    }

    /// The second step of a login.
    pub fn login_code(&mut self, code: &str) -> Result<(), String> {
        let req = self.request("POST", "/login/verify");
        let res = self.send("/login/verify", req, Some(Body::Form(&[("code", code)])))?;
        match res.status() {
            303 => Ok(()),
            _ => Err("that code was not accepted".to_owned()),
        }
    }

    /// Asks the site to email a login code, during a login's second step.
    pub fn login_email_code(&mut self) -> Result<(), String> {
        let req = self.request("POST", "/login/verify/email");
        self.send("/login/verify/email", req, Some(Body::Form(&[])))
            .map(|_| ())
    }

    pub fn logout(&mut self) -> Result<(), String> {
        let req = self.request("POST", "/logout");
        let r = self.send("/logout", req, Some(Body::Form(&[])));
        self.jar.0.retain(|k, _| k.contains("anon"));
        r.map(|_| ())
    }

    /// The signed-in username, and the ids of the puzzles they have solved.
    pub fn me(&mut self) -> Result<(Option<String>, HashSet<String>), String> {
        let v: serde_json::Value = self.json("GET", "/api/me/progress", None)?;
        let user = v["user"].as_str().map(str::to_owned);
        let solved = v["solves"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok((user, solved))
    }

    /// A live puzzle's instance: `action` is `None` (look), `Some("start")` or
    /// `Some("stop")`.
    pub fn instance(&mut self, id: &str, action: Option<&str>) -> Result<Instance, String> {
        check_id(id)?;
        let (method, path) = match action {
            None => ("GET", format!("/api/p/{id}/instance")),
            Some("start") => ("POST", format!("/api/p/{id}/instance")),
            Some("stop") => ("POST", format!("/api/p/{id}/instance/stop")),
            Some(a) => return Err(format!("unknown action {a}")),
        };
        self.json(method, &path, None)
    }
}

enum Body<'a> {
    Json(serde_json::Value),
    Form(&'a [(&'a str, &'a str)]),
}

/// A puzzle id as the site makes them: lowercase letters, digits and hyphens.
pub fn check_id(id: &str) -> Result<(), String> {
    if !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(())
    } else {
        Err(format!("{id:?} is not a puzzle id"))
    }
}

/// A file path from the site, as a relative path that stays inside the
/// download directory.
pub fn safe_path(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    let ok = !path.is_empty()
        && !path.contains('\\')
        && p.components().all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(p.to_path_buf())
    } else {
        Err(format!(
            "{path:?}: not a safe file path; refusing to write it"
        ))
    }
}

/// HTML from the site (an explainer) as plain text for a terminal.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut tag = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match (in_tag, c) {
            (false, '<') => {
                in_tag = true;
                tag.clear();
            }
            (true, '>') => {
                in_tag = false;
                let t = tag
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                match t.as_str() {
                    "p" | "pre" | "h1" | "h2" | "h3" | "ul" | "ol" | "blockquote"
                        if tag.starts_with('/') =>
                    {
                        out.push_str("\n\n")
                    }
                    "br" => out.push('\n'),
                    "li" if !tag.starts_with('/') => out.push_str("- "),
                    "li" => out.push('\n'),
                    _ => {}
                }
            }
            (true, c) => tag.push(c),
            (false, c) => out.push(c),
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&");
    let mut lines: Vec<&str> = Vec::new();
    for l in out.lines() {
        if l.trim().is_empty() && lines.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        lines.push(l.trim_end());
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jar_keeps_what_the_site_sets_and_drops_what_it_clears() {
        let mut j = Jar::default();
        j.absorb("necropsy_session=abc; Path=/; HttpOnly; SameSite=Lax");
        j.absorb("necropsy_anon=xyz; Path=/; Max-Age=31536000");
        assert_eq!(
            j.header(60),
            "necropsy_anon=xyz; necropsy_session=abc; necropsy_tz=60"
        );
        j.absorb("necropsy_session=; Path=/; Max-Age=0");
        assert!(!j.0.contains_key("necropsy_session"));
        j.absorb("necropsy_anon=gone; Max-Age=0");
        assert!(j.0.is_empty());
        j.absorb("garbage");
        assert!(j.0.is_empty());
    }

    #[test]
    fn offsets_parse_and_sites_resolve() {
        assert_eq!(parse_offset("+0530"), Some(330));
        assert_eq!(parse_offset("-0800"), Some(-480));
        assert_eq!(parse_offset("+0000"), Some(0));
        assert_eq!(parse_offset("0800"), None);
        assert_eq!(parse_offset("+08"), None);
        assert_eq!(
            resolve_site(Some("http://localhost:8080/"), Some("x".into())),
            "http://localhost:8080"
        );
        assert_eq!(
            resolve_site(None, Some("https://dev.example".into())),
            "https://dev.example"
        );
        assert_eq!(resolve_site(None, Some(" ".into())), DEFAULT_SITE);
    }

    #[test]
    fn file_paths_stay_inside_the_download_directory() {
        assert!(safe_path("capture.pcap").is_ok());
        assert!(safe_path("logs/day1/auth.log").is_ok());
        for bad in ["", "../x", "a/../../x", "/etc/passwd", "a\\..\\b", "./x"] {
            assert!(safe_path(bad).is_err(), "{bad}");
        }
        assert!(check_id("c2-gate").is_ok());
        assert!(check_id("../admin").is_err());
        assert!(check_id("A").is_err());
    }

    #[test]
    fn explainers_read_as_text() {
        let t = html_to_text("<p>The answer is <code>m.lindqvist</code> &amp; not <em>j</em>.</p><ul><li>one</li><li>two</li></ul><p>x &lt; y</p>");
        assert_eq!(
            t,
            "The answer is m.lindqvist & not j.\n\n- one\n- two\n\nx < y"
        );
    }

    #[test]
    fn the_store_is_private_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("necropsy-cli-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::default();
        s.sites
            .entry("https://x".into())
            .or_default()
            .cookies
            .absorb("a=b");
        s.save(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("state.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let back = Store::load(&dir);
        assert_eq!(back.sites["https://x"].cookies.0["a"], "b");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
