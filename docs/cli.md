# Command-line client

`necropsy` plays the site from a terminal: today's daily, its files saved to disk and checked, answers, hints and live instances. The same binary carries the pack authoring tools as `necropsy pack ...`.

## Installing

```bash
curl -fsSL https://necropsy.dev/install.sh | sh
```

The site serves the installer at `/install.sh`, the same file as `install.sh` in the repository (built into the server, so it is the version deployed). `https://raw.githubusercontent.com/urashyl/necropsy/main/install.sh` is the same file from GitHub.

`install.sh`:

1. downloads the release build for this system (Linux or macOS, x86_64 or arm64) from the newest `cli-v*` GitHub release, and checks it against that release's `SHA256SUMS`. A build that fails the check is not installed, and nothing is built in its place;
2. with no build for this system, compiles one with cargo instead. Run as a file from a checkout (`sh install.sh`), it builds that checkout; piped in, it builds the release's tag from GitHub. Without cargo it stops and points to <https://rustup.rs>;
3. installs the binary as `~/.local/bin/necropsy`;
4. if that directory is not on your `PATH`, adds it, once, in the file your shell reads: `~/.zshrc` for zsh, `~/.bashrc` (and `~/.bash_profile` if there is one) for bash, `~/.config/fish/conf.d/necropsy.fish` for fish, else `~/.profile`. The added lines start with `# added by the necropsy installer`.

| Option | Environment | |
| --- | --- | --- |
| `--version cli-vX.Y.Z` | `NECROPSY_VERSION` | That release instead of the newest. |
| `--dir DIR` | `NECROPSY_INSTALL_DIR` | Install there instead of `~/.local/bin`. |
| `--from-source` | `NECROPSY_FROM_SOURCE=1` | Build with cargo even when there is a release build. |
| `--no-modify-path` | `NECROPSY_NO_MODIFY_PATH=1` | Leave the shell's files alone. |

Run it again to update. To uninstall, delete `~/.local/bin/necropsy`, the lines it added, and `~/.config/necropsy`.

**Arch Linux:** the AUR package `necropsy` builds the release tag with cargo and installs `/usr/bin/necropsy`. Its `PKGBUILD` is in `packaging/aur/necropsy/`.

**From a checkout without the installer:** `cargo install --path crates/necropsy-cli`.

## Playing

```text
necropsy                      today's daily (the same as necropsy today)
necropsy today [--dir DIR]    today's daily: its brief, and its files saved in DIR (default ./<id>)
necropsy list [daily|intro|library]
necropsy show <id>            a puzzle's brief, hint count and files
necropsy get <id> [--dir DIR] save its files and brief.md
necropsy answer <id> <answer...>
necropsy hint <id>            reveal the next hint
necropsy hints <id>           the hints revealed so far
necropsy start <id>           start your instance of a live puzzle, and print its address
necropsy stop <id>
necropsy instance <id>        its address and time left
necropsy login
necropsy logout
necropsy whoami
```

- **Today** is today in your timezone (from `date +%z`, or `NECROPSY_TZ_MIN` in minutes ahead of UTC), as in the browser.
- **Files** are saved with their paths, and each is checked against the size and SHA-256 the site lists for it before it is written. A file that does not match is not saved, and the command fails. A path that would leave the directory (`..`, an absolute path) is refused.
- **A generated puzzle's files are yours**, as in the browser: signed out, the client keeps the site's `necropsy_anon` cookie so the files and answer stay the same between runs; signed in, they are your account's.
- **Answers:** a correct one prints the explainer as text. Signed in, the solve is recorded with the server's own time, and on a live daily the client says whether it was your ranked attempt ([leaderboards.md](leaderboards.md)) and gives the proof link if one is needed ([moderation.md](moderation.md)). A wrong one prints "Not it." and exits 1.
- **Hints:** signed in, the server counts them, as on the site. Signed out, the client remembers how many you have seen.
- **Live puzzles** need you signed in. A site with a captcha on starting instances refuses the client: start the instance in the browser, then use its address from the terminal.
- **Signing in** is by a code made on the site, never a password: see below.

### Signing in

The client never asks for a password: there is nothing to brute-force through it, and a password never touches the terminal.

1. `necropsy login` prints `<site>/cli/login`.
2. Open it in a browser and sign in there as usual, two-step verification included. The page asks you to confirm, then shows a one-time code: 32 hex digits in groups of four.
3. Paste the code into the terminal (input is hidden; with stdin not a terminal, one line is read from it).
4. The client trades it at `POST /api/cli/token` for a session of its own, and the site emails you that the command-line client signed in.

A code works once, for 10 minutes, and only its hash is stored. An address may try 10 codes in 10 minutes. `necropsy logout` ends the client's session; changing your password ends every session, the client's included.

### Settings

| | |
| --- | --- |
| `--site URL`, `NECROPSY_SITE` | The site to play. Default `https://necropsy.dev`. |
| `NECROPSY_CONFIG_DIR` | Where the client keeps its state. Default `$XDG_CONFIG_HOME/necropsy`, else `~/.config/necropsy`. |
| `NECROPSY_TZ_MIN` | Your timezone in minutes ahead of UTC, instead of `date +%z`. |

The state is `state.json` (mode 0600): per site, its cookies (the session, and the signed-out id) and the hints seen signed out. `logout` removes the session.

## Authoring

`necropsy pack <command>` runs the pack tools: the same commands, arguments and output as `pack-tool` (`validate`, `gen-build`, `check-gen`, `solve-browser`, `seal`, `open`, `fetch-wrap-key`, `check-sealed`, `new-master-key`, `wrap-key`, `rewrap`, `hash`, `gen`). They are documented with what they do: [pack-format.md](pack-format.md), [generators.md](generators.md), [sealing.md](sealing.md), [browser-solver.md](browser-solver.md). `necropsy pack help` lists them.

```bash
necropsy pack validate packs
necropsy pack seal my-daily
```

`cargo run -q --bin pack-tool -- ...` still works in a checkout, and is what CI runs.

## The API it uses

| Route | |
| --- | --- |
| `GET /api/puzzles` | `{"today": id \| null, "puzzles": [{"id", "track", "number", "title", "date", "difficulty", "tags", "live", "generated", "today"}]}`: what the viewer can play now. |
| `GET /api/p/{id}` | The same fields, plus `brief_md`, `hints` (a count), `url`, `workspace_url` and `files: [{"path", "size", "kind", "sha256", "url"}]`. Addresses are paths on the site. A generated puzzle's files are the asker's, and a signed-out asker gets the `necropsy_anon` cookie. Unreleased puzzles are `404`. |

| `GET /cli/login`, `POST /cli/login` | The page, signed in, that makes a one-time sign-in code. The code is shown once (`Cache-Control: no-store`). |
| `POST /api/cli/token` | `{"code": "..."}` for a session cookie and `{"username"}`. `400` for a wrong, used or expired code, or a disabled or unverified account; `429` after 10 tries from an address in 10 minutes. |
| `GET /install.sh` | The installer. |

The rest is the site's existing API ([web.md](web.md#routes)): `POST /api/p/{id}/answer`, `/beat`, `/hint`, `/instance`, `/instance/stop`, `GET /api/me/progress`, and `POST /logout`. The client sends `necropsy_tz` as the browser does. Nothing in these routes is more than a puzzle page shows: no answer, explainer before solving, or hint before it is revealed.

## Releasing

1. Set the new version in the root `Cargo.toml` (`[workspace.package] version`), and in `packaging/aur/necropsy/PKGBUILD` (`pkgver`, and `pkgrel=1`) and `.SRCINFO` (`pkgver`, and the `source` tag). `tools/cli/test-install.sh` (in CI) fails if they disagree.
2. Merge, then tag the merge commit and push the tag:

   ```bash
   git tag cli-v0.2.0
   ```

   ```bash
   git push origin cli-v0.2.0
   ```

3. `.github/workflows/release-cli.yml` checks that the tag matches the version, builds static Linux binaries (x86_64, aarch64, musl) and macOS ones (arm64, and x86_64 cross-compiled), runs the client's tests, and publishes the release with `SHA256SUMS`. `install.sh` picks it up from then on.
4. **AUR:** in your clone of the AUR package's git repository, copy in `PKGBUILD` and `.SRCINFO`, check it builds (`makepkg -si`), and push. With `makepkg` at hand, regenerate `.SRCINFO` with `makepkg --printsrcinfo > .SRCINFO` rather than editing it. The package builds from the git tag, so it has no source checksum to update.

## When something breaks

| Symptom | Cause, and what to do |
| --- | --- |
| `necropsy: command not found` after installing | The shell has not read the new `PATH` line. Open a new terminal, or run the `export PATH=...` line the installer printed. |
| The installer says the build does not match its SHA-256 | The download is damaged or not the release's. Run it again; if it still fails, do not install it, and check the release on GitHub. |
| The installer says there is no release build and no cargo | Install Rust from <https://rustup.rs>, or use a system with a release build. |
| `error: sign in first: necropsy login` | The command needs an account: live instances, and recording solves. |
| `error: ... That code is wrong, used or expired` | Each code works once, for 10 minutes. Make a new one at `/cli/login`, and paste all of it. |
| `error: ... Too many tries` | Ten codes from your address in ten minutes. Wait, then make a new one. |
| `error: ... does not match the SHA-256 the site listed` | The file changed between listing and download, or something between you and the site altered it. Run the command again; if it repeats, report it. |
| `error: cannot reach ...` | The site is down or blocked, or `--site` / `NECROPSY_SITE` is wrong. The client uses `HTTPS_PROXY` if set, except for local sites. |
| The wrong daily is "today" | Your timezone came out wrong: set `NECROPSY_TZ_MIN`. |
| A release build fails for one platform | The release job stops and publishes nothing. Fix it, delete the tag (`git push --delete origin cli-vX.Y.Z`), and tag again. |
