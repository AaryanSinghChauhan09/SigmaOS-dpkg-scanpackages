// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! dpkg-scanpackages — generate a Packages index for a .deb directory.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sigmaos_dpkg_scanpackages::{
    parse_override_file, render_packages, scan_packages_with_options, ScanOptions,
};

const USAGE: &str = "usage: dpkg-scanpackages [options] binary-dir [override-file [path-prefix]]\n\
\x20  Scans binary-dir recursively for .deb files and prints a Packages\n\
\x20  index (deb822 stanzas sorted by Package/Version) to stdout.\n\
\x20options:\n\
\x20  -a, -A, --arch <arch>  architecture to scan for (matches <arch> and all)\n\
\x20  -m, --multiversion     allow multiple versions of a single package\n\
\x20  -?, -h, --help         this help\n";

fn main() -> ExitCode {
    let mut dir: Option<PathBuf> = None;
    let mut override_file: Option<PathBuf> = None;
    let mut path_prefix: Option<String> = None;
    let mut opts = ScanOptions::default();

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-h" | "--help" | "-?" => {
                eprint!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-m" | "--multiversion" => {
                opts.multiversion = true;
            }
            "-a" | "-A" | "--arch" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("dpkg-scanpackages: option {a} requires an argument");
                    return ExitCode::from(2);
                }
                opts.arch = Some(args[i].clone());
            }
            s if s.starts_with("--arch=") => {
                opts.arch = Some(s["--arch=".len()..].to_string());
            }
            s if s.starts_with('-') => {
                eprintln!("dpkg-scanpackages: unknown option {s:?}");
                return ExitCode::from(2);
            }
            s => {
                if dir.is_none() {
                    dir = Some(PathBuf::from(s));
                } else if override_file.is_none() {
                    override_file = Some(PathBuf::from(s));
                } else if path_prefix.is_none() {
                    path_prefix = Some(s.to_string());
                } else {
                    eprintln!("dpkg-scanpackages: unexpected argument {s:?}");
                    return ExitCode::from(2);
                }
            }
        }
        i += 1;
    }

    let Some(dir) = dir else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };

    if let Some(ov_path) = override_file {
        match fs::read_to_string(&ov_path) {
            Ok(text) => opts.overrides = parse_override_file(&text),
            Err(e) => {
                eprintln!("dpkg-scanpackages: read {}: {e}", ov_path.display());
                return ExitCode::from(1);
            }
        }
    }
    opts.path_prefix = path_prefix;

    match scan_packages_with_options(&dir, &opts) {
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
