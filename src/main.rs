// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! dpkg-scanpackages — generate a Packages index for a .deb directory.

use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    ExitCode::from(sigmaos_dpkg_scanpackages::execute(&args) as u8)
}
