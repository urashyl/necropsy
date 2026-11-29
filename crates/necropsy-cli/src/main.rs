// SPDX-License-Identifier: AGPL-3.0-or-later
//! `necropsy`: play necropsy from a terminal, and the pack authoring tools.
//! See docs/cli.md.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use necropsy_cli::{
    config_dir, html_to_text, local_tz_min, resolve_site, Client, Login, Puzzle, Store,
};

const USAGE: &str = "usage: necropsy [--site URL] <command>

Playing
  today [--dir DIR]          today's daily: its brief, and its files saved in DIR (default ./<id>)
  list [daily|intro|library] the puzzles you can play now (* solved, live and generated marked)
  show <id>                  a puzzle's brief, hint count and files
  get <id> [--dir DIR]       save a puzzle's files (each checked against its SHA-256) and brief
  answer <id> <answer...>    check an answer; a correct one prints the explainer
  hint <id>                  reveal the next hint (and the ones before it)
  hints <id>                 the hints revealed so far
  start <id> | stop <id>     start or stop your instance of a live puzzle (signed in)
  instance <id>              your instance's address and time left

Account
  login [username]           sign in (password and code are asked for, never arguments)
  logout
  whoami

Authoring
  pack <command> ...         the pack tools (validate, gen-build, seal, ...): necropsy pack help

  version, help

The site is --site, else NECROPSY_SITE, else https://necropsy.dev.";

struct Ctx {
    store: Store,
    dir: PathBuf,
    client: Client,
}

impl Ctx {
    fn save(&mut self) {
        let site = self
            .store
            .sites
            .entry(self.client.site.clone())
            .or_default();
        site.cookies = self.client.jar.clone();
        if let Err(e) = self.store.save(&self.dir) {
            eprintln!("warning: could not save state: {e}");
        }
    }

    fn hints_seen(&self, id: &str) -> usize {
        self.store
            .sites
            .get(&self.client.site)
            .and_then(|s| s.hints.get(id))
            .copied()
            .unwrap_or(0)
    }

    fn set_hints_seen(&mut self, id: &str, n: usize) {
        self.store
            .sites
            .entry(self.client.site.clone())
            .or_default()
            .hints
            .insert(id.to_owned(), n);
    }
}

fn flag_value(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    match args.iter().position(|a| a == name) {
        Some(i) => {
            if i + 1 >= args.len() {
                return Err(format!("{name} needs a value"));
            }
            let v = args.remove(i + 1);
            args.remove(i);
            Ok(Some(v))
        }
        None => Ok(None),
    }
}

fn one_id(args: &[String], cmd: &str) -> Result<String, String> {
    match args {
        [id] => Ok(id.clone()),
        _ => Err(format!("usage: necropsy {cmd} <id>")),
    }
}

fn kind_marks(p: &necropsy_cli::Summary) -> String {
    let mut m = Vec::new();
    if p.live {
        m.push("live");
    }
    if p.generated {
        m.push("yours");
    }
    if m.is_empty() {
        String::new()
    } else {
        format!(" ({})", m.join(", "))
    }
}

fn print_puzzle(site: &str, p: &Puzzle) {
    let s = &p.summary;
    let label = match s.track.as_str() {
        "daily" => format!("Daily #{}", s.number),
        "intro" => format!("Intro #{}", s.number),
        _ => format!("Library #{}", s.number),
    };
    println!("{label}: {}{}", s.title, kind_marks(s));
    let mut facts = vec![format!("difficulty {} of 5", s.difficulty)];
    if let Some(d) = &s.date {
        facts.push(d.clone());
    }
    if !s.tags.is_empty() {
        facts.push(s.tags.join(", "));
    }
    println!("{}\n", facts.join(" · "));
    println!("{}\n", p.brief_md.trim());
    if p.summary.generated {
        println!(
            "These files are yours: other players get different ones, with a different answer."
        );
    }
    for f in &p.files {
        println!("  {}  {} bytes", f.path, f.size);
    }
    if p.hints > 0 {
        println!("{} hints: necropsy hint {}", p.hints, s.id);
    }
    if s.live {
        println!("Live: necropsy start {} (signed in)", s.id);
    }
    println!("Browser: {site}{}", p.workspace_url);
}

fn get(ctx: &mut Ctx, id: &str, dir: Option<String>) -> Result<(), String> {
    let p = ctx.client.puzzle(id)?;
    let dir = PathBuf::from(dir.unwrap_or_else(|| id.to_owned()));
    let saved = ctx.client.download(&p, &dir)?;
    for f in saved {
        println!("saved {}", f.display());
    }
    Ok(())
}

fn prompt(label: &str) -> Result<String, String> {
    eprint!("{label}");
    std::io::stderr().flush().ok();
    let mut s = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut s)
        .map_err(|e| e.to_string())?;
    Ok(s.trim().to_owned())
}

fn secret(label: &str) -> Result<String, String> {
    if std::io::stdin().is_terminal() {
        rpassword::prompt_password(label).map_err(|e| e.to_string())
    } else {
        // Piped in (a password manager): one line from stdin.
        prompt("")
    }
}

fn run(ctx: &mut Ctx, cmd: &str, mut args: Vec<String>) -> Result<ExitCode, String> {
    match cmd {
        "today" => {
            let dir = flag_value(&mut args, "--dir")?;
            let list = ctx.client.puzzles()?;
            let Some(id) = list.today else {
                return Err("no daily is out yet".into());
            };
            let p = ctx.client.puzzle(&id)?;
            print_puzzle(&ctx.client.site, &p);
            println!();
            get(ctx, &id, dir)?;
        }
        "list" => {
            let track = args.first().cloned();
            let list = ctx.client.puzzles()?;
            let solved = ctx.client.me().map(|(_, s)| s).unwrap_or_default();
            for p in list
                .puzzles
                .iter()
                .filter(|p| track.as_deref().is_none_or(|t| p.track == t))
            {
                println!(
                    "{} {:<22} {:<8} {:>3}  {}{}{}",
                    if solved.contains(&p.id) { "*" } else { " " },
                    p.id,
                    p.track,
                    p.number,
                    p.title,
                    kind_marks(p),
                    if p.today { "  <- today" } else { "" }
                );
            }
        }
        "show" => {
            let p = ctx.client.puzzle(&one_id(&args, cmd)?)?;
            print_puzzle(&ctx.client.site, &p);
        }
        "get" => {
            let dir = flag_value(&mut args, "--dir")?;
            get(ctx, &one_id(&args, cmd)?, dir)?;
        }
        "answer" => {
            if args.len() < 2 {
                return Err("usage: necropsy answer <id> <answer...>".into());
            }
            let id = args.remove(0);
            let a = ctx.client.answer(&id, &args.join(" "))?;
            if !a.correct {
                println!("Not it.");
                return Ok(ExitCode::from(1));
            }
            println!("Correct.");
            if let (Some(s), Some(h)) = (a.seconds, a.hints) {
                println!("Recorded: {}:{:02}, {h} hints.", s / 60, s % 60);
            }
            match a.attempt.as_deref() {
                Some("ranked") => println!("That was your ranked attempt."),
                Some("personal") => println!("Recorded as a personal attempt (not ranked)."),
                _ => {}
            }
            if let Some(u) = a.proof_url {
                println!("Your ranked solve needs a proof: {}{u}", ctx.client.site);
            }
            if let Some(h) = a.explainer_html {
                println!("\n{}", html_to_text(&h));
            }
        }
        "hint" | "hints" => {
            let id = one_id(&args, cmd)?;
            let have = ctx.hints_seen(&id);
            let h = ctx.client.hints(&id, have, cmd == "hint")?;
            if !h.user {
                ctx.set_hints_seen(&id, h.hints);
            }
            if h.texts.is_empty() {
                println!("No hints revealed. necropsy hint {id} shows the first.");
            }
            for (i, t) in h.texts.iter().enumerate() {
                println!("{}. {t}", i + 1);
            }
        }
        "start" | "stop" | "instance" => {
            let id = one_id(&args, cmd)?;
            let action = match cmd {
                "start" => Some("start"),
                "stop" => Some("stop"),
                _ => None,
            };
            let i = ctx.client.instance(&id, action).map_err(|e| {
                if e.contains("captcha") {
                    format!("{e} This site needs a captcha to start one: start it in the browser.")
                } else {
                    e
                }
            })?;
            match (i.active, i.url) {
                (true, Some(u)) => {
                    println!("{u}");
                    if let Some(s) = i.seconds_left {
                        println!("{} minutes left", (s + 59) / 60);
                    }
                }
                _ => println!("No instance running."),
            }
        }
        "login" => {
            let username = match args.first() {
                Some(u) => u.clone(),
                None => prompt("Username: ")?,
            };
            let password = secret("Password: ")?;
            if ctx.client.login(&username, &password)? == Login::NeedCode {
                let mut code = secret("Code (authenticator or recovery; Enter to email one): ")?;
                if code.is_empty() {
                    ctx.client.login_email_code()?;
                    code = secret("Code from the email: ")?;
                }
                ctx.client.login_code(&code)?;
            }
            println!("Signed in to {} as {username}.", ctx.client.site);
        }
        "logout" => {
            ctx.client.logout()?;
            println!("Signed out.");
        }
        "whoami" => match ctx.client.me()?.0 {
            Some(u) => println!("{u} on {}", ctx.client.site),
            None => println!("Not signed in to {}.", ctx.client.site),
        },
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // The authoring tools take their own arguments, `--site` included.
    if args.first().map(String::as_str) == Some("pack") {
        let rest = args.split_off(1);
        if rest.first().map(String::as_str) == Some("help") || rest.is_empty() {
            return necropsy_pack::tool::run("necropsy pack", &[]);
        }
        return necropsy_pack::tool::run("necropsy pack", &rest);
    }
    let site_flag = match flag_value(&mut args, "--site") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let cmd = if args.is_empty() {
        "today".to_owned()
    } else {
        args.remove(0)
    };
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        "version" | "--version" | "-V" => {
            println!("necropsy {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let site = resolve_site(site_flag.as_deref(), std::env::var("NECROPSY_SITE").ok());
    let dir = config_dir();
    let store = Store::load(&dir);
    let jar = store
        .sites
        .get(&site)
        .map(|s| s.cookies.clone())
        .unwrap_or_default();
    let mut ctx = Ctx {
        client: Client::new(&site, jar, local_tz_min()),
        store,
        dir,
    };
    let r = run(&mut ctx, &cmd, args);
    ctx.save();
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
