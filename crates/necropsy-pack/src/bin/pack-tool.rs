// SPDX-License-Identifier: AGPL-3.0-or-later
//! `pack-tool`: the authoring tool. The same commands are `necropsy pack ...`
//! in the installed client (docs/cli.md); see `necropsy_pack::tool`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    necropsy_pack::tool::run("pack-tool", &args)
}
