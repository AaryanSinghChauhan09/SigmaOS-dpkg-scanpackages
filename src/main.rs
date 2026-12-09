// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! dpkg-scanpackages — generate a Packages index for a .deb directory.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use sigmaos_dpkg_scanpackages::{render_packages, scan_packages};

const USAGE: &str = "usage: dpkg-scanpackages [options] binary-dir [override-file]\n\
\x20  Scans binary-dir recursively for .deb files and prints a Packages\n\
\x20  index (deb822 stanzas sorted by Package/Version) to stdout.\n\
\x20options:\n\
\x20  -h, --help     this help\n";

fn main() -> ExitCode {
    let mut dir: Option<PathBuf> = None;
    let mut _override: Option<PathBuf> = None;
    for a in env::args().skip(1) {
        match a.as_str() {
            "-h" | "--help" => {
                eprint!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            s if s.starts_with('-') => {
                eprintln!("dpkg-scanpackages: unknown option {s:?}");
                return ExitCode::from(2);
            }
            s => {
                if dir.is_none() {
                    dir = Some(PathBuf::from(s));
                } else {
                    _override = Some(PathBuf::from(s));
                }
            }
        }
    }
    let Some(dir) = dir else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    match scan_packages(&dir) {
        Ok(entries) => {
            print!("{}", render_packages(&entries));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("dpkg-scanpackages: {e}");
            ExitCode::from(1)
        }
    }
}
