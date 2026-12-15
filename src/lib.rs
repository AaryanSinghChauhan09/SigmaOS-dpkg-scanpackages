// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! dpkg-scanpackages — faithful port of the reference perl tool
//! (dpkg 1.22.x): scans a directory tree for `*.deb` files (or the
//! `--type`/`--arch` filtered names), reads each binary package's
//! `control` member via `dpkg-deb -I`, applies override files, and
//! emits a `Packages` index on stdout.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering};

use regex::Regex;

// ---------------------------------------------------------------------------
// perl $! / diagnostics model (same as sibling dpkg-dev ports)
// ---------------------------------------------------------------------------

static LAST_ERRNO: AtomicI32 = AtomicI32::new(0);
/// perl `$?` — raw wait status of the most recently reaped child.
static LAST_STATUS: AtomicI32 = AtomicI32::new(0);
/// report_pretty's `state $use_color` — resolved on first report.
static REPORT_COLOR: AtomicI32 = AtomicI32::new(-1); // -1 = unresolved

fn record_errno(e: &std::io::Error) {
    LAST_ERRNO.store(e.raw_os_error().unwrap_or(0), Ordering::Relaxed);
}

/// A successful read that reaches EOF clears perl's `$!` to 0.
fn clear_errno() {
    LAST_ERRNO.store(0, Ordering::Relaxed);
}

/// perl `$?` raw wait status for a reaped child.
fn exit_status_raw(status: &std::process::ExitStatus) -> i32 {
    if let Some(c) = status.code() {
        c << 8
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            let sig = status.signal().unwrap_or(0);
            let core = if status.core_dumped() { 0x80 } else { 0 };
            sig | core
        }
        #[cfg(not(unix))]
        {
            255
        }
    }
}

/// Record a reaped child's raw wait status into `$?`.
fn record_status(raw: i32) {
    LAST_STATUS.store(raw, Ordering::Relaxed);
}

fn errno_string() -> String {
    let n = LAST_ERRNO.load(Ordering::Relaxed);
    let s = std::io::Error::from_raw_os_error(if n == 0 { 2 } else { n }).to_string();
    s.split(" (os error").next().unwrap_or(&s).to_string()
}

/// Emit a perl `use warnings` diagnostic in the exact upstream format:
/// "<msg> at <file> line <n>.\n"
fn perl_warn(file: &str, line: u32, msg: &str) {
    eprintln!("{} at {} line {}.", msg, file, line);
}

fn errno_string_of(e: &std::io::Error) -> String {
    let n = e.raw_os_error().unwrap_or(0);
    let s = std::io::Error::from_raw_os_error(if n == 0 { 2 } else { n }).to_string();
    s.split(" (os error").next().unwrap_or(&s).to_string()
}

fn die_status() -> i32 {
    // perl die: $! if nonzero, else $? >> 8 if $?, else 255.
    let n = LAST_ERRNO.load(Ordering::Relaxed);
    if n != 0 {
        n
    } else {
        let s = LAST_STATUS.load(Ordering::Relaxed);
        if s != 0 {
            s >> 8
        } else {
            255
        }
    }
}

#[derive(Debug)]
struct Die(String);

impl Die {
    fn message(&self) -> &str {
        &self.0
    }
}

/// Dpkg::ErrorHandling::setup_color — resolved lazily on first report.
/// 'auto' probes `-t *STDOUT or -t *STDERR`; a failed `-t` leaves
/// ENOTTY(25) in `$!`. 'always'/'never' skip the probes entirely.
fn report_use_color() -> bool {
    let cached = REPORT_COLOR.load(Ordering::Relaxed);
    if cached >= 0 {
        return cached == 1;
    }
    let mode = std::env::var("DPKG_COLORS").unwrap_or_else(|_| "auto".to_string());
    let use_color = match mode.as_str() {
        "always" => true,
        "auto" => {
            use std::io::IsTerminal;
            // `-t *STDOUT or -t *STDERR`: a failed isatty leaves ENOTTY.
            if !std::io::stdout().is_terminal() {
                LAST_ERRNO.store(25, Ordering::Relaxed);
            }
            std::io::stdout().is_terminal() || std::io::stderr().is_terminal()
        }
        _ => false,
    };
    REPORT_COLOR.store(if use_color { 1 } else { 0 }, Ordering::Relaxed);
    use_color
}

/// Term::ANSIColor attribute codes used by %report_mode.
fn color_code(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "info" => "32",      // green
        "notice" => "33",    // yellow
        "warning" => "1;33", // bold yellow
        "error" => "1;31",   // bold red
        _ => return None,
    })
}

fn report_line(prog: &str, kind: &str, msg: &str) -> String {
    if report_use_color() {
        if let Some(code) = color_code(kind) {
            return format!("\x1b[1m{prog}: \x1b[0m\x1b[{code}m{kind}\x1b[0m: {msg}");
        }
    }
    format!("{prog}: {kind}: {msg}")
}

fn error_die(prog: &str, msg: &str) -> Die {
    Die(format!("{}\n", report_line(prog, "error", msg)))
}

fn warning_msg(prog: &str, msg: &str) {
    let _ = writeln!(std::io::stderr(), "{}", report_line(prog, "warning", msg));
}

fn info_msg(prog: &str, msg: &str) {
    let _ = writeln!(std::io::stderr(), "{}", report_line(prog, "info", msg));
}

fn warn_die(_prog: &str, d: &Die) {
    // perl `warn $@` — message already ends with newline.
    let _ = write!(std::io::stderr(), "{}", d.message());
}

fn usageerr(prog: &str, msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "{}", report_line(prog, "error", msg));
    let _ = writeln!(std::io::stderr());
    let _ = writeln!(
        std::io::stderr(),
        "Use --help for program usage information."
    );
    std::process::exit(2);
}

fn prog_name(argv0: &str) -> String {
    argv0.rsplit('/').next().unwrap_or(argv0).to_string()
}

// ---------------------------------------------------------------------------
// Dpkg::Control::Hash — stanza storage (canonical field names)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Stanza {
    /// (canonical name, lowercase key, value) in insertion order.
    /// value None = perl undef.
    fields: Vec<(String, String, Option<String>)>,
    index: HashMap<String, usize>,
    out_order: Vec<String>,
    allow_pgp: bool,
    is_pgp_signed: bool,
}

impl Stanza {
    fn get(&self, name: &str) -> Option<&str> {
        self.index
            .get(&name.to_lowercase())
            .and_then(|&i| self.fields[i].2.as_deref())
    }

    /// tied-hash STORE: canonicalize name, overwrite or append.
    fn set(&mut self, name: &str, value: Option<String>) {
        let canon = field_capitalize(name);
        let k = canon.to_lowercase();
        if let Some(&i) = self.index.get(&k) {
            self.fields[i].2 = value;
        } else {
            self.index.insert(k.clone(), self.fields.len());
            self.fields.push((canon, k, value));
        }
    }

    /// append "\n<line>" to an existing field (parse continuation).
    /// On an undef value perl warns (HashCore.pm line 254) then the
    /// result is "\n<line>".
    fn append(&mut self, key_lc: &str, line: &str) {
        if let Some(&i) = self.index.get(key_lc) {
            match &mut self.fields[i].2 {
                Some(v) => {
                    v.push('\n');
                    v.push_str(line);
                }
                None => {
                    perl_warn(
                        "/usr/share/perl5/Dpkg/Control/HashCore.pm",
                        254,
                        "Use of uninitialized value in concatenation (.) or string",
                    );
                    self.fields[i].2 = Some(format!("\n{}", line));
                }
            }
        }
    }
}

fn field_capitalize(name: &str) -> String {
    let lower = name.to_lowercase();
    match lower.as_str() {
        "architectures" => return "Architectures".into(),
        "auto-built-package" => return "Auto-Built-Package".into(),
        "binary" => return "Binary".into(),
        "binary-only" => return "Binary-Only".into(),
        "binary-only-changes" => return "Binary-Only-Changes".into(),
        "breaks" => return "Breaks".into(),
        "bugs" => return "Bugs".into(),
        "build-architecture" => return "Build-Architecture".into(),
        "build-conflicts" => return "Build-Conflicts".into(),
        "build-conflicts-arch" => return "Build-Conflicts-Arch".into(),
        "build-conflicts-indep" => return "Build-Conflicts-Indep".into(),
        "build-date" => return "Build-Date".into(),
        "build-depends" => return "Build-Depends".into(),
        "build-depends-arch" => return "Build-Depends-Arch".into(),
        "build-depends-indep" => return "Build-Depends-Indep".into(),
        "build-essential" => return "Build-Essential".into(),
        "build-kernel-version" => return "Build-Kernel-Version".into(),
        "build-origin" => return "Build-Origin".into(),
        "build-path" => return "Build-Path".into(),
        "build-profiles" => return "Build-Profiles".into(),
        "build-tainted-by" => return "Build-Tainted-By".into(),
        "built-for-profiles" => return "Built-For-Profiles".into(),
        "built-using" => return "Built-Using".into(),
        "butautomaticupgrades" => return "ButAutomaticUpgrades".into(),
        "changed-by" => return "Changed-By".into(),
        "changelogs" => return "Changelogs".into(),
        "changes" => return "Changes".into(),
        "checksums-md5" => return "Checksums-Md5".into(),
        "checksums-sha1" => return "Checksums-Sha1".into(),
        "checksums-sha256" => return "Checksums-Sha256".into(),
        "classes" => return "Classes".into(),
        "closes" => return "Closes".into(),
        "codename" => return "Codename".into(),
        "comment" => return "Comment".into(),
        "components" => return "Components".into(),
        "conffiles" => return "Conffiles".into(),
        "config-version" => return "Config-Version".into(),
        "conflicts" => return "Conflicts".into(),
        "copyright" => return "Copyright".into(),
        "date" => return "Date".into(),
        "depends" => return "Depends".into(),
        "description" => return "Description".into(),
        "directory" => return "Directory".into(),
        "disclaimer" => return "Disclaimer".into(),
        "distribution" => return "Distribution".into(),
        "enhances" => return "Enhances".into(),
        "environment" => return "Environment".into(),
        "essential" => return "Essential".into(),
        "features" => return "Features".into(),
        "filename" => return "Filename".into(),
        "files" => return "Files".into(),
        "format" => return "Format".into(),
        "homepage" => return "Homepage".into(),
        "installed-build-depends" => return "Installed-Build-Depends".into(),
        "installed-size" => return "Installed-Size".into(),
        "installer-menu-item" => return "Installer-Menu-Item".into(),
        "kernel-version" => return "Kernel-Version".into(),
        "label" => return "Label".into(),
        "license" => return "License".into(),
        "maintainer" => return "Maintainer".into(),
        "md5sum" => return "MD5sum".into(),
        "multi-arch" => return "Multi-Arch".into(),
        "no-support-for-architecture-all" => return "No-Support-for-Architecture-all".into(),
        "notautomatic" => return "NotAutomatic".into(),
        "origin" => return "Origin".into(),
        "package" => return "Package".into(),
        "package-list" => return "Package-List".into(),
        "package-type" => return "Package-Type".into(),
        "parent" => return "Parent".into(),
        "pre-depends" => return "Pre-Depends".into(),
        "priority" => return "Priority".into(),
        "protected" => return "Protected".into(),
        "provides" => return "Provides".into(),
        "recommends" => return "Recommends".into(),
        "replaces" => return "Replaces".into(),
        "restrictions" => return "Restrictions".into(),
        "rules-requires-root" => return "Rules-Requires-Root".into(),
        "section" => return "Section".into(),
        "sha1" => return "SHA1".into(),
        "sha256" => return "SHA256".into(),
        "size" => return "Size".into(),
        "source" => return "Source".into(),
        "standards-version" => return "Standards-Version".into(),
        "static-built-using" => return "Static-Built-Using".into(),
        "status" => return "Status".into(),
        "subarchitecture" => return "Subarchitecture".into(),
        "suggests" => return "Suggests".into(),
        "suite" => return "Suite".into(),
        "tag" => return "Tag".into(),
        "task" => return "Task".into(),
        "test-command" => return "Test-Command".into(),
        "tests" => return "Tests".into(),
        "tests-directory" => return "Tests-Directory".into(),
        "testsuite" => return "Testsuite".into(),
        "testsuite-triggers" => return "Testsuite-Triggers".into(),
        "timestamp" => return "Timestamp".into(),
        "triggers-awaited" => return "Triggers-Awaited".into(),
        "triggers-pending" => return "Triggers-Pending".into(),
        "uploaders" => return "Uploaders".into(),
        "upstream-contact" => return "Upstream-Contact".into(),
        "upstream-name" => return "Upstream-Name".into(),
        "urgency" => return "Urgency".into(),
        "valid-until" => return "Valid-Until".into(),
        "vcs-arch" => return "Vcs-Arch".into(),
        "vcs-browser" => return "Vcs-Browser".into(),
        "vcs-bzr" => return "Vcs-Bzr".into(),
        "vcs-cvs" => return "Vcs-Cvs".into(),
        "vcs-darcs" => return "Vcs-Darcs".into(),
        "vcs-git" => return "Vcs-Git".into(),
        "vcs-hg" => return "Vcs-Hg".into(),
        "vcs-mtn" => return "Vcs-Mtn".into(),
        "vcs-svn" => return "Vcs-Svn".into(),
        "vendor" => return "Vendor".into(),
        "vendor-url" => return "Vendor-Url".into(),
        "version" => return "Version".into(),
        _ => {}
    }
    // generic: ucfirst each '-'-separated segment of the lc name
    lower
        .split('-')
        .map(|seg| {
            let mut c = seg.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("-")
}

// ---------------------------------------------------------------------------
// control types / field order (Dpkg::Control::FieldsCore)
// ---------------------------------------------------------------------------

const BIN_DEP: &[&str] = &[
    "pre-depends",
    "depends",
    "recommends",
    "suggests",
    "enhances",
    "conflicts",
    "breaks",
    "replaces",
    "provides",
    "built-using",
    "static-built-using",
];
const BIN_CHECKSUMS: &[&str] = &["md5sum", "sha1", "sha256"];

/// field_ordered_list(CTRL_REPO_PKG) — canonical display names in
/// output order.
fn ordered_names_repo_pkg() -> Vec<String> {
    let mut v: Vec<&str> = Vec::new();
    v.extend([
        "package",
        "package-type",
        "source",
        "version",
        "kernel-version",
        "built-for-profiles",
        "auto-built-package",
        "architecture",
        "subarchitecture",
        "installer-menu-item",
        "build-essential",
        "essential",
        "protected",
        "origin",
        "bugs",
        "maintainer",
        "installed-size",
    ]);
    v.extend(BIN_DEP);
    v.extend(["filename", "size"]);
    v.extend(BIN_CHECKSUMS);
    v.extend([
        "section",
        "priority",
        "multi-arch",
        "homepage",
        "description",
        "tag",
        "task",
    ]);
    v.iter().map(|n| field_capitalize(n)).collect()
}

// ---------------------------------------------------------------------------
// HashCore::output
// ---------------------------------------------------------------------------

fn stanza_output(st: &Stanza) -> String {
    // keys %$self are canonical names; rank by out_order position
    // (case-insensitive compare is equivalent since both sides are the
    // same canonicalization), unordered fields sort by name cmp.
    let rank = |name: &str| -> Option<usize> { st.out_order.iter().position(|o| o == name) };
    let mut keys: Vec<&(String, String, Option<String>)> = st.fields.iter().collect();
    keys.retain(|(_, l, _)| !l.is_empty());
    keys.sort_by(|a, b| match (rank(&a.0), rank(&b.0)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.0.cmp(&b.0),
    });
    let mut out = String::new();
    for (name, _lc, value) in keys {
        // undef value: drop_empty regex warns then skips (HashCore.pm:382)
        let Some(value) = value else {
            perl_warn(
                "/usr/share/perl5/Dpkg/Control/HashCore.pm",
                382,
                "Use of uninitialized value $value in pattern match (m//)",
            );
            continue;
        };
        // drop_empty: skip whitespace-only values
        if !value.chars().any(|c| !c.is_whitespace()) {
            continue;
        }
        let mut lines = value.split('\n');
        let first = lines.next().unwrap_or("");
        let mut kv = format!("{name}:");
        if !first.is_empty() {
            kv.push(' ');
            kv.push_str(first);
        }
        kv.push('\n');
        for l in lines {
            let l = l.trim_end_matches(|c: char| c.is_whitespace());
            if l.is_empty() || l.chars().all(|c| c == '.') {
                kv.push_str(" .");
                kv.push_str(l);
                kv.push('\n');
            } else {
                kv.push(' ');
                kv.push_str(l);
                kv.push('\n');
            }
        }
        out.push_str(&kv);
    }
    out
}

// ---------------------------------------------------------------------------
// HashCore::parse — exact port (one stanza per call)
// ---------------------------------------------------------------------------

fn is_perl_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// perl split /\s*:\s*/, $_, 2 — returns (name, value).
/// For a line without a colon-match the whole line is the name.
fn split_field(line: &str) -> (String, Option<String>) {
    match line.find(':') {
        Some(ci) => {
            let name = line[..ci].trim_end_matches(is_perl_ws).to_string();
            let value = line[ci + 1..].trim_start_matches(is_perl_ws).to_string();
            (name, Some(value))
        }
        None => (line.to_string(), None),
    }
}

fn parse_stanza(
    text: &str,
    desc: &str,
    allow_pgp: bool,
    order: &[String],
    prog: &str,
) -> Result<(Stanza, bool), Die> {
    let mut st = Stanza {
        allow_pgp,
        ..Stanza::default()
    };
    st.out_order = order.to_vec();
    let mut paraborder = true;
    let mut parabody = false;
    let mut cf: Option<String> = None; // lowercase canonical key
    let mut expect_pgp_sig = false;
    let mut is_pgp_signed = false;
    let mut line_no: u32 = 0;

    macro_rules! perr {
        ($msg:expr) => {
            return Err(error_die(
                prog,
                &format!("syntax error in {} at line {}: {}", desc, line_no, $msg),
            ))
        };
    }

    let all: Vec<&str> = text.lines().collect();
    let mut pos = 0usize;

    macro_rules! read_line {
        () => {{
            let l = all.get(pos).copied();
            if l.is_some() {
                pos += 1;
                line_no += 1;
            }
            l.map(|s| s.to_string())
        }};
    }

    while let Some(raw) = read_line!() {
        // chomp removes only the input record separator (\n); \r stays
        // but is then removed by s/\s+$//. lines() already removed \n
        // (and \r\n — equivalent since \r is perl-\s anyway).
        let armor = raw.clone();
        let line = raw.trim_end_matches(is_perl_ws).to_string();

        if line.is_empty() && paraborder {
            continue;
        }
        let lead = line.chars().next().unwrap_or('\0');
        if lead == '#' {
            continue;
        }
        paraborder = false;

        let (name, value) = split_field(&line);
        if !name.is_empty() && name.chars().all(|c| !is_perl_ws(c)) {
            parabody = true;
            if lead == '-' {
                perr!("field cannot start with a hyphen");
            }
            let canon = field_capitalize(&name);
            let k = canon.to_lowercase();
            if st.index.contains_key(&k) {
                perr!(&format!("duplicate field {} found", name));
            }
            st.index.insert(k.clone(), st.fields.len());
            st.fields.push((canon, k.clone(), value));
            cf = Some(k);
        } else if line.starts_with(|c: char| is_perl_ws(c)) {
            // m/^\s(\s*\S.*)$/ — $1 = line[1..] when it contains \S
            let cont = &line[1..];
            if !cont.chars().any(|c| !is_perl_ws(c)) {
                perr!("line with unknown format (not field-colon-value)");
            }
            let cfk = match &cf {
                Some(k) => k.clone(),
                None => perr!("continued value line not in field"),
            };
            let mut cl = cont.to_string();
            if !cl.is_empty() && cl.chars().all(|c| c == '.') {
                cl = cl[1..].to_string();
            }
            st.append(&cfk, &cl);
        } else if line.is_empty()
            || (expect_pgp_sig
                && armor.trim_end_matches([' ', '\t', '\r']) == "-----BEGIN PGP SIGNATURE-----")
        {
            if expect_pgp_sig {
                // skip blank lines
                let mut found = false;
                let mut found_line = String::new();
                while let Some(l) = read_line!() {
                    if !l.trim().is_empty() {
                        found = true;
                        found_line = l.trim_end().to_string();
                        break;
                    }
                }
                if !found {
                    perr!("expected OpenPGP signature, found end of file after blank line");
                }
                if found_line != "-----BEGIN PGP SIGNATURE-----" {
                    perr!(&format!(
                        "expected OpenPGP signature, found something else '{}'",
                        found_line
                    ));
                }
                // skip signature body
                let mut closed = false;
                while let Some(l) = read_line!() {
                    if l.trim_end() == "-----END PGP SIGNATURE-----" {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    perr!("unfinished OpenPGP signature");
                }
                is_pgp_signed = true;
            }
            st.is_pgp_signed = is_pgp_signed;
            break; // stanza finished
        } else if armor.trim_end_matches([' ', '\t', '\r']) == "-----BEGIN PGP SIGNED MESSAGE-----"
        {
            expect_pgp_sig = true;
            if st.allow_pgp && !parabody {
                // skip OpenPGP headers until blank line
                while let Some(l) = read_line!() {
                    if l.trim().is_empty() {
                        break;
                    }
                }
            } else {
                perr!("OpenPGP signature not allowed here");
            }
        } else {
            perr!("line with unknown format (not field-colon-value)");
        }
    }

    if expect_pgp_sig && !is_pgp_signed {
        perr!("unfinished OpenPGP signature");
    }

    // perl: return defined($cf)
    Ok((st, cf.is_some()))
}

// ---------------------------------------------------------------------------
// Dpkg::Version — version_check / version_compare (check => 1 dies)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct DpkgVersion {
    epoch: String,
    no_epoch: bool,
    upstream: String,
    revision: String,
    no_revision: bool,
}

impl DpkgVersion {
    /// `Dpkg::Version->new($ver)` — no validation.
    fn new(ver: &str) -> Self {
        let (epoch, no_epoch, rest) = match ver.split_once(':') {
            Some((e, r)) if !r.is_empty() => (e.to_string(), false, r),
            _ => (String::new(), true, ver),
        };
        let (upstream, revision, no_revision) = match rest.rsplit_once('-') {
            Some((u, r)) => (u.to_string(), r.to_string(), false),
            None => (rest.to_string(), String::new(), true),
        };
        DpkgVersion {
            epoch,
            no_epoch,
            upstream,
            revision,
            no_revision,
        }
    }
}

/// `version_check($version)` on a plain string.
fn version_check(ver: &str) -> bool {
    if ver.is_empty() {
        return false;
    }
    let v = DpkgVersion::new(ver);
    let epoch = if v.no_epoch { "0" } else { v.epoch.as_str() };
    if epoch.is_empty() {
        return false;
    }
    if v.upstream.is_empty() {
        return false;
    }
    let revision = if v.no_revision {
        "0"
    } else {
        v.revision.as_str()
    };
    if revision.is_empty() {
        return false;
    }
    if !v.upstream.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    if ver
        .chars()
        .any(|c| !matches!(c, '-' | '+' | ':' | '.' | '0'..='9' | 'a'..='z' | 'A'..='Z' | '~'))
    {
        return false;
    }
    if !epoch.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    true
}

/// `version_split_digits` — split at digit/non-digit boundaries.
fn split_digits(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_digit: Option<bool> = None;
    for c in s.chars() {
        let d = c.is_ascii_digit();
        if let Some(cd) = cur_digit {
            if cd != d {
                out.push(std::mem::take(&mut cur));
            }
        }
        cur_digit = Some(d);
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `_version_order` — char ordering for version_compare_string.
fn version_order(x: Option<char>) -> i64 {
    match x {
        None => 0,
        Some('~') => -1,
        Some(c) if c.is_ascii_digit() => c as i64 - '0' as i64 + 1,
        Some(c) if c.is_ascii_alphabetic() => c as i64,
        Some(c) => c as i64 + 256,
    }
}

/// `version_compare_string($a, $b)` — char-wise with version_order.
fn version_compare_string(a: &str, b: &str) -> i32 {
    let mut ac = a.chars();
    let mut bc = b.chars();
    loop {
        let (x, y) = (version_order(ac.next()), version_order(bc.next()));
        if x == 0 && y == 0 {
            return 0;
        }
        if x > y {
            return 1;
        }
        if x < y {
            return -1;
        }
    }
}

/// `version_compare_part($a, $b)` — split_digits then pairwise compare.
fn version_compare_part(a: &str, b: &str) -> i32 {
    let mut ai = split_digits(a).into_iter();
    let mut bi = split_digits(b).into_iter();
    loop {
        let (x, y) = (ai.next(), bi.next());
        if x.is_none() && y.is_none() {
            return 0;
        }
        let xs = x.as_deref().unwrap_or("");
        let ys = y.as_deref().unwrap_or("");
        let xs = if xs.is_empty() || xs == "0" { "0" } else { xs };
        let ys = if ys.is_empty() || ys == "0" { "0" } else { ys };
        let xn = xs.bytes().all(|b| b.is_ascii_digit());
        let yn = ys.bytes().all(|b| b.is_ascii_digit());
        if xn && yn {
            let cmp = cmp_digit_str(xs, ys);
            if cmp != 0 {
                return cmp;
            }
        } else {
            let c = version_compare_string(xs, ys);
            if c != 0 {
                return c;
            }
        }
    }
}

/// Numeric compare of two all-digit strings.
fn cmp_digit_str(a: &str, b: &str) -> i32 {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    let (a, b) = (
        if a.is_empty() { "0" } else { a },
        if b.is_empty() { "0" } else { b },
    );
    match a.len().cmp(&b.len()).then_with(|| a.cmp(b)) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// `_comparison` — epoch, upstream, revision parts in order.
fn version_compare_parts(a: &DpkgVersion, b: &DpkgVersion) -> i32 {
    let ae = if a.no_epoch { "0" } else { a.epoch.as_str() };
    let be = if b.no_epoch { "0" } else { b.epoch.as_str() };
    let r = version_compare_part(ae, be);
    if r != 0 {
        return r;
    }
    let r = version_compare_part(&a.upstream, &b.upstream);
    if r != 0 {
        return r;
    }
    let ar = if a.no_revision {
        "0"
    } else {
        a.revision.as_str()
    };
    let br = if b.no_revision {
        "0"
    } else {
        b.revision.as_str()
    };
    version_compare_part(ar, br)
}

/// `version_compare($a, $b)` on plain (possibly undef) strings.
/// Dies via error() when either side is not a valid version.
fn version_compare_str(prog: &str, a: Option<&str>, b: Option<&str>) -> Result<i32, Die> {
    // Undef interpolates into error()'s "$a"/"$b" — "in string" warnings
    // at Version.pm:261 ($a) and :263 ($b), then '%s is not a valid
    // version' dies with an empty %s.
    let check = |v: Option<&str>, line: u32, var: &str| -> Result<String, Die> {
        match v {
            None => {
                perl_warn(
                    "/usr/share/perl5/Dpkg/Version.pm",
                    line,
                    &format!("Use of uninitialized value {} in string", var),
                );
                Err(error_die(prog, " is not a valid version"))
            }
            Some(s) => {
                if !version_check(s) {
                    Err(error_die(prog, &format!("{} is not a valid version", s)))
                } else {
                    Ok(s.to_string())
                }
            }
        }
    };
    let sa = check(a, 261, "$a")?;
    let sb = check(b, 263, "$b")?;
    let va = DpkgVersion::new(&sa);
    let vb = DpkgVersion::new(&sb);
    Ok(version_compare_parts(&va, &vb))
}

// ---------------------------------------------------------------------------
// Dpkg::Checksums — single-file checksums for a selected algorithm list
// ---------------------------------------------------------------------------

fn hex_lower(data: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(data.len() * 2);
    for &b in data {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

fn alg_digest(alg: &str, data: &[u8]) -> String {
    use sha2::Digest;
    match alg {
        "md5" => hex_lower(&md5::Md5::digest(data)),
        "sha1" => hex_lower(&sha1::Sha1::digest(data)),
        "sha256" => hex_lower(&sha2::Sha256::digest(data)),
        _ => String::new(),
    }
}

/// checksums_get_list() = sort keys %CHECKSUMS → md5, sha1, sha256
fn checksums_get_list() -> [&'static str; 3] {
    ["md5", "sha1", "sha256"]
}

fn checksums_is_supported(alg: &str) -> bool {
    checksums_get_list().contains(&alg.to_lowercase().as_str())
}

/// Dpkg::Checksums for one file: `add_from_file($fn, checksums => \@algs)`.
#[derive(Default)]
struct FileSums {
    /// (st_dev-independent) size in bytes
    size: u64,
    /// lc(alg) -> hex digest
    sums: HashMap<String, String>,
}

impl FileSums {
    fn add_from_file(&mut self, path: &str, algs: &[String], prog: &str) -> Result<(), Die> {
        // stat($file) for size — succeeds on directories too.
        let size = match std::fs::metadata(path) {
            Ok(m) => {
                LAST_ERRNO.store(0, Ordering::Relaxed);
                m.len()
            }
            Err(e) => {
                record_errno(&e);
                return Err(error_die(
                    prog,
                    &format!("cannot fstat file {}: {}", path, errno_string()),
                ));
            }
        };
        // open+addfile: a directory reads as empty content.
        let data = if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) {
            Vec::new()
        } else {
            match std::fs::read(path) {
                Ok(d) => d,
                Err(e) => {
                    record_errno(&e);
                    return Err(error_die(
                        prog,
                        &format!("cannot open file {}: {}", path, errno_string()),
                    ));
                }
            }
        };
        self.size = size;
        for alg in algs {
            let lc = alg.to_lowercase();
            self.sums.insert(lc.clone(), alg_digest(&lc, &data));
        }
        Ok(())
    }

    /// get_checksum($file, $alg) — alg lowercased.
    fn get(&self, alg: &str) -> Option<&str> {
        self.sums.get(&alg.to_lowercase()).map(String::as_str)
    }
}

// ---------------------------------------------------------------------------
// compression-aware file reading (Dpkg::Compression::FileHandle)
// ---------------------------------------------------------------------------

fn compression_program(file: &str) -> Option<&'static str> {
    if file.ends_with(".gz") {
        Some("gzip")
    } else if file.ends_with(".bz2") {
        Some("bzip2")
    } else if file.ends_with(".xz") {
        Some("xz")
    } else if file.ends_with(".lzma") {
        Some("lzma")
    } else {
        None
    }
}

/// Read a possibly-compressed file (FileHandle->new + readline).
fn read_compressed(path: &str, prog: &str) -> Result<String, Die> {
    use std::io::Read;
    if let Some(cmd) = compression_program(path) {
        let mut child = std::process::Command::new(cmd)
            .arg("-dc")
            .arg(path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .map_err(|e| {
                record_errno(&e);
                error_die(prog, &format!("cannot read {}: {}", path, errno_string()))
            })?;
        let mut buf = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut buf)
            .map_err(|e| {
                record_errno(&e);
                error_die(prog, &format!("cannot read {}: {}", path, errno_string()))
            })?;
        clear_errno();
        if let Ok(st) = child.wait() {
            record_status(exit_status_raw(&st));
        }
        Ok(String::from_utf8_lossy(&buf).to_string())
    } else {
        // perl open()+readline on a directory succeeds and yields
        // nothing (read(2) fails EISDIR internally) — treat as empty.
        if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) {
            LAST_ERRNO.store(0, Ordering::Relaxed);
            return Ok(String::new());
        }
        match std::fs::read(path) {
            Ok(b) => {
                LAST_ERRNO.store(0, Ordering::Relaxed);
                Ok(String::from_utf8_lossy(&b).to_string())
            }
            Err(e) => {
                record_errno(&e);
                Err(error_die(
                    prog,
                    &format!("cannot read {}: {}", path, errno_string()),
                ))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// perl split helpers for override files
// ---------------------------------------------------------------------------

/// perl `split /\s+/, $s, $limit` — whitespace-run separators; a leading
/// run yields an empty first field; the last field keeps the unsplit
/// remainder (including interior whitespace); trailing empty fields
/// dropped when no limit forces them.
fn perl_split_ws_limit(s: &str, limit: usize) -> Vec<String> {
    let b = s.as_bytes();
    let n = b.len();
    let mut fields: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    // find ws-runs as separators
    while i < n && fields.len() + 1 < limit {
        if is_perl_ws(b[i] as char) {
            // separator match = maximal ws run starting at i
            let mut e = i;
            while e < n && is_perl_ws(b[e] as char) {
                e += 1;
            }
            fields.push(s[start..i].to_string());
            i = e;
            start = e;
        } else {
            i += 1;
        }
    }
    fields.push(s[start..].to_string());
    // perl split drops trailing empty fields (when limit not reached
    // they can't occur anyway since s/\s+$// ran first).
    while fields.last().map(|x| x.is_empty()).unwrap_or(false) && fields.len() > 1 {
        fields.pop();
    }
    fields
}

/// perl `split /,/, $s` — comma only, keeps interior empties, drops
/// trailing empties.
fn perl_split_comma(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split(',').map(str::to_string).collect();
    while v.last().is_some_and(|t| t.is_empty()) {
        v.pop();
    }
    v
}

/// perl regex split via `find_iter`: fields between matches, leading
/// and interior empties kept, trailing empties dropped.
fn perl_regex_split(s: &str, re: &Regex) -> Vec<String> {
    let mut out = Vec::new();
    let mut prev = 0usize;
    for m in re.find_iter(s) {
        out.push(s[prev..m.start()].to_string());
        prev = m.end();
    }
    out.push(s[prev..].to_string());
    while out.last().is_some_and(|t| t.is_empty()) {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------------------
// override files
// ---------------------------------------------------------------------------

struct OverrideResult {
    /// package name -> stanza list is mutated in place; this is the set
    /// of package names seen in the override file ($overridden).
    overridden: HashSet<String>,
    /// spurious override entries, in file order (@spuriousover)
    spurious: Vec<String>,
    /// @changedmaint entries (file/package order preserved)
    changedmaint: Vec<String>,
    /// @samemaint entries
    samemaint: Vec<String>,
}

/// `load_override($override)` — runs AFTER all .debs are processed.
fn load_override(
    file: &str,
    packages: &mut HashMap<String, Vec<Stanza>>,
    prog: &str,
) -> Result<OverrideResult, Die> {
    let text = read_compressed(file, prog)?;
    let arrow_re = Regex::new(r"(.+?)\s*=>\s*(.+)").unwrap();
    let maint_split_re = Regex::new(r"\s*//\s*").unwrap();
    let mut res = OverrideResult {
        overridden: HashSet::new(),
        spurious: Vec::new(),
        changedmaint: Vec::new(),
        samemaint: Vec::new(),
    };
    for raw in text.lines() {
        // s/\#.*//; s/\s+$//; next unless $_
        let line = match raw.find('#') {
            Some(i) => &raw[..i],
            None => raw,
        };
        let line = line.trim_end_matches(is_perl_ws);
        if line.is_empty() || line == "0" {
            continue;
        }
        let data = perl_split_ws_limit(line, 4);
        let p = data.first().cloned().unwrap_or_default();
        let priority = data.get(1).cloned();
        let section = data.get(2).cloned();
        let maintainer = data.get(3).cloned();

        let Some(list) = packages.get_mut(&p) else {
            res.spurious.push(p.clone());
            continue;
        };

        for package in list.iter_mut() {
            if let Some(maint) = &maintainer {
                // perl truthiness: "" and "0" are false
                if !(maint.is_empty() || maint == "0") {
                    if let Some(caps) = arrow_re.captures(maint) {
                        let oldmaint = caps.get(1).unwrap().as_str().to_string();
                        let newmaint = caps.get(2).unwrap().as_str().to_string();
                        let debmaint = package.get("Maintainer").map(str::to_string);
                        let froms = perl_regex_split(&oldmaint, &maint_split_re);
                        // none { $debmaint eq $_ } — grep evaluates all
                        let mut hit = false;
                        for f in &froms {
                            match &debmaint {
                                Some(m) => {
                                    if m == f {
                                        hit = true;
                                    }
                                }
                                None => perl_warn(
                                    "/usr/bin/dpkg-scanpackages",
                                    113,
                                    "Use of uninitialized value $debmaint in string eq",
                                ),
                            }
                        }
                        if !hit {
                            // sprintf line 115: $$package{Maintainer}
                            // undef warns "in sprintf".
                            let mdisp = match &debmaint {
                                Some(m) => m.clone(),
                                None => {
                                    perl_warn(
                                        "/usr/bin/dpkg-scanpackages",
                                        115,
                                        "Use of uninitialized value in sprintf",
                                    );
                                    String::new()
                                }
                            };
                            res.changedmaint.push(format!(
                                "  {} (package says {}, not {})",
                                p, mdisp, oldmaint
                            ));
                        } else {
                            package.set("Maintainer", Some(newmaint));
                        }
                    } else {
                        // elsif ($$package{Maintainer} eq $maintainer)
                        // line 120: undef Maintainer warns then fails.
                        if package.get("Maintainer").is_none() {
                            perl_warn(
                                "/usr/bin/dpkg-scanpackages",
                                120,
                                "Use of uninitialized value in string eq",
                            );
                        }
                        if package.get("Maintainer") == maintainer.as_deref() {
                            res.samemaint.push(format!("  {} ({})", p, maint));
                        } else {
                            warning_msg(
                                prog,
                                &format!("unconditional maintainer override for {}", p),
                            );
                            package.set("Maintainer", Some(maint.clone()));
                        }
                    }
                }
            }
            package.set("Priority", priority.clone());
            package.set("Section", section.clone());
        }
        res.overridden.insert(p.clone());
    }
    Ok(res)
}

/// `load_override_extra($file)` — field overrides keyed by package name.
fn load_override_extra(
    file: &str,
    packages: &mut HashMap<String, Vec<Stanza>>,
    prog: &str,
) -> Result<(), Die> {
    let text = read_compressed(file, prog)?;
    for raw in text.lines() {
        let line = match raw.find('#') {
            Some(i) => &raw[..i],
            None => raw,
        };
        let line = line.trim_end_matches(is_perl_ws);
        if line.is_empty() || line == "0" {
            continue;
        }
        let data = perl_split_ws_limit(line, 3);
        let p = data.first().cloned().unwrap_or_default();
        let field = data.get(1).cloned();
        let value = data.get(2).cloned();
        let Some(list) = packages.get_mut(&p) else {
            continue;
        };
        match &field {
            Some(f) => {
                let fname = f.clone();
                for package in list.iter_mut() {
                    package.set(&fname, value.clone());
                }
            }
            None => {
                // $$package{$field} with undef $field — line 151.
                for package in list.iter_mut() {
                    perl_warn(
                        "/usr/bin/dpkg-scanpackages",
                        151,
                        "Use of uninitialized value $field in hash element",
                    );
                    package.set("", value.clone());
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// File::Find walk — faithful port of find({follow=>1,follow_skip=>2})
// ---------------------------------------------------------------------------

struct FindState {
    /// (st_dev, st_ino) -> encounter count (SLnkSeen, shared map)
    seen: HashMap<(u64, u64), u32>,
}

fn inode_key(md: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (md.dev(), md.ino())
}

/// Lexically normalize a path: resolve "." and ".." components.
fn normalize_path(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let absolute = p.starts_with('/');
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.last().map(|x| *x != "..").unwrap_or(false) {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            _ => parts.push(c),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{}", joined)
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Follow_SymLink: returns Some(resolved_path) or None (undef → the
/// caller still calls wanted() but does not descend).
enum Follow {
    Resolved(String),
    Unresolvable,
}

fn follow_symlink(path: &str, st: &mut FindState) -> Follow {
    let mut cur = path.to_string();
    loop {
        let md = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(_) => return Follow::Unresolvable,
        };
        let key = inode_key(&md);
        let cnt = st.seen.entry(key).or_insert(0);
        let old = *cnt;
        *cnt += 1;
        if old >= 1 {
            return Follow::Unresolvable;
        }
        if md.file_type().is_symlink() {
            let target = match std::fs::read_link(&cur) {
                Ok(t) => t.to_string_lossy().to_string(),
                Err(_) => return Follow::Unresolvable,
            };
            cur = if target.starts_with('/') {
                normalize_path(&target)
            } else {
                let parent = match cur.rfind('/') {
                    Some(i) => &cur[..i],
                    None => ".",
                };
                normalize_path(&format!(
                    "{}/{}",
                    if parent.is_empty() { "." } else { parent },
                    target
                ))
            };
            continue;
        }
        return Follow::Resolved(cur);
    }
}

struct StackEntry {
    /// File::Find::name (display path)
    name: String,
    /// resolved absolute-ish path used for reading
    resolved: String,
    /// top-level dir: wanted() fires with $_ = "."
    is_top: bool,
}

fn find_archives(dir: &str, filter: &Regex, out: &mut Vec<String>, st: &mut FindState) {
    // Proc_Top_Item: top_item trailing-slash stripped unless root
    // ("" stays "", "/" stays "/").  Exactly one '/' is removed.
    let top = if dir == "/" {
        "/".to_string()
    } else {
        let mut t = dir;
        if t.len() > 1 && t.ends_with('/') {
            t = &t[..t.len() - 1];
        }
        t.to_string()
    };
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    // File::Find resolves top items to absolute normalized paths
    // (fast_abs_path collapses "." and "..").
    let abs_top = normalize_path(&if top.starts_with('/') {
        top.clone()
    } else if top == "." || top.is_empty() {
        cwd.clone()
    } else {
        format!("{}/{}", cwd, top)
    });

    // A top-level symlink is resolved by File::Find::follow.
    let top_is_symlink = std::fs::symlink_metadata(&abs_top)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if top_is_symlink {
        match follow_symlink(&abs_top, st) {
            Follow::Resolved(r) => {
                if std::fs::metadata(&r).map(|m| m.is_dir()).unwrap_or(false) {
                    // A top-level symlink to a directory is followed like a
                    // directory top: wanted() fires with $_ = "." and child
                    // names keep the symlink path as prefix.
                    if let Ok(md) = std::fs::metadata(&r) {
                        let key = inode_key(&md);
                        st.seen.insert(key, 1);
                    }
                    let mut stack = vec![StackEntry {
                        name: top.clone(),
                        resolved: r,
                        is_top: true,
                    }];
                    while let Some(se) = stack.pop() {
                        if se.is_top {
                            wanted_entry(&se.name, ".", filter, out);
                        } else {
                            wanted_entry(&se.name, basename_of(&se.name), filter, out);
                        }
                        scan_entries(&se, &mut stack, st, filter, out);
                    }
                    return;
                }
                let (dir_part, file_part) = match r.rfind('/') {
                    Some(i) => (&r[..=i], &r[i + 1..]),
                    None => ("", r.as_str()),
                };
                let chdir_ok = dir_part.is_empty()
                    || dir_part == "/"
                    || std::fs::metadata(dir_part)
                        .map(|m| m.is_dir())
                        .unwrap_or(false);
                if !chdir_ok {
                    return;
                }
                wanted_entry(&r, file_part, filter, out);
            }
            _ => return,
        }
        return;
    }

    let is_dir_top = std::fs::metadata(&abs_top)
        .map(|m| m.is_dir())
        .unwrap_or(false);

    if !is_dir_top {
        let (dir_part, file_part) = match abs_top.rfind('/') {
            Some(i) => (&abs_top[..=i], &abs_top[i + 1..]),
            None => ("", abs_top.as_str()),
        };
        let chdir_ok = if dir_part.is_empty() || dir_part == "/" {
            true
        } else {
            match std::fs::metadata(dir_part) {
                Ok(m) => m.is_dir(),
                Err(_) => false,
            }
        };
        if !chdir_ok {
            let e = std::fs::metadata(dir_part).err();
            let msg = match e {
                Some(ref e) if e.raw_os_error() == Some(20) => "Not a directory".to_string(),
                Some(ref e) => errno_string_of(e),
                None => "Not a directory".to_string(),
            };
            eprintln!(
                "Couldn't chdir {}: {}\n at /usr/bin/dpkg-scansources line 307.",
                dir_part, msg
            );
            return;
        }
        wanted_entry(&abs_top, file_part, filter, out);
        return;
    }

    if let Ok(md) = std::fs::metadata(&abs_top) {
        let key = inode_key(&md);
        st.seen.insert(key, 1);
    }
    let mut stack = vec![StackEntry {
        name: top.clone(),
        resolved: abs_top.clone(),
        is_top: true,
    }];
    while let Some(se) = stack.pop() {
        // wanted() fires for the top-level dir with $_ = "." and for
        // other dirs with $_ = basename, before scanning children.
        if se.is_top {
            wanted_entry(&se.name, ".", filter, out);
        } else {
            wanted_entry(&se.name, basename_of(&se.name), filter, out);
        }
        scan_entries(&se, &mut stack, st, filter, out);
    }
}

fn basename_of(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// wanted(): push $File::Find::name when $_ matches the find filter.
fn wanted_entry(name: &str, underscore: &str, filter: &Regex, out: &mut Vec<String>) {
    if filter.is_match(underscore) {
        out.push(name.to_string());
    }
}

fn scan_entries(
    se: &StackEntry,
    stack: &mut Vec<StackEntry>,
    st: &mut FindState,
    filter: &Regex,
    out: &mut Vec<String>,
) {
    let rd = match std::fs::read_dir(&se.resolved) {
        Ok(r) => r,
        Err(_) => return,
    };
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let fn_name = e.file_name().to_string_lossy().to_string();
        let child_name = if se.name == "/" {
            format!("/{}", fn_name)
        } else {
            format!("{}/{}", se.name, fn_name)
        };
        let child_resolved = format!("{}/{}", se.resolved.trim_end_matches('/'), fn_name);
        match follow_symlink(&child_resolved, st) {
            Follow::Unresolvable => {
                wanted_entry(&child_name, &fn_name, filter, out);
            }
            Follow::Resolved(r) => {
                let is_dir = std::fs::metadata(&r).map(|m| m.is_dir()).unwrap_or(false);
                if is_dir {
                    subdirs.push(StackEntry {
                        name: child_name,
                        resolved: r,
                        is_top: false,
                    });
                } else {
                    wanted_entry(&child_name, &fn_name, filter, out);
                }
            }
        }
    }
    for sd in subdirs {
        stack.push(sd);
    }
}

// ---------------------------------------------------------------------------
// process_deb
// ---------------------------------------------------------------------------

struct Ctx<'a> {
    pathprefix: &'a str,
    checksums: &'a [String],
    multiversion: bool,
    medium: Option<&'a str>,
    prog: &'a str,
}

fn process_deb(
    fn_: &str,
    packages: &mut HashMap<String, Vec<Stanza>>,
    multi_instances: &mut Vec<String>,
    ctx: &Ctx,
) -> Result<(), Die> {
    // open my $output_fh, '-|', 'dpkg-deb', '-I', $fn, 'control'
    let mut child = match std::process::Command::new("dpkg-deb")
        .arg("-I")
        .arg(fn_)
        .arg("control")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            // perl child exec failure diagnostic, then open() fails.
            eprintln!(
                "Can't exec \"dpkg-deb\": {} at /usr/bin/dpkg-scanpackages line 163.",
                errno_string_of(&e)
            );
            record_errno(&e);
            return Err(error_die(
                ctx.prog,
                &format!("cannot fork for dpkg-deb: {}", errno_string()),
            ));
        }
    };
    let mut buf = Vec::new();
    {
        use std::io::Read;
        if let Some(mut so) = child.stdout.take() {
            if so.read_to_end(&mut buf).is_ok() {
                // readline() hitting EOF clears perl's $!.
                clear_errno();
            }
        }
    }

    let text = String::from_utf8_lossy(&buf).to_string();
    let order = ordered_names_repo_pkg();
    let (mut fields, seen) = parse_stanza(&text, fn_, false, &order, ctx.prog)?;
    if !seen {
        // parse() failed → error() dies before close $output_fh, so the
        // child's wait status never reaches $?.  Reap silently.
        let _ = child.wait();
        return Err(error_die(
            ctx.prog,
            &format!("couldn't parse control information from {}", fn_),
        ));
    }
    // close $output_fh — sets $? to the child's raw wait status.
    let status = child.wait().map_err(|e| {
        record_errno(&e);
        error_die(
            ctx.prog,
            &format!("cannot fork for dpkg-deb: {}", errno_string()),
        )
    })?;
    let q = exit_status_raw(&status);
    record_status(q);
    // if ($?) warn+skip
    if q != 0 {
        warning_msg(
            ctx.prog,
            &format!(
                "'dpkg-deb -I {} control' exited with {}, skipping package",
                fn_, q
            ),
        );
        return Ok(());
    }

    let p = match fields.get("Package") {
        Some(p) => p.to_string(),
        None => {
            return Err(error_die(
                ctx.prog,
                &format!("no Package field in control file of {}", fn_),
            ))
        }
    };

    if packages.contains_key(&p) && !ctx.multiversion {
        // first stored instance
        let (old_filename, old_version) = {
            let pkg = &packages[&p][0];
            (
                pkg.get("Filename").map(str::to_string),
                pkg.get("Version").map(str::to_string),
            )
        };
        if multi_instances.is_empty() {
            if let Some(f) = &old_filename {
                multi_instances.push(f.clone());
            }
        }
        multi_instances.push(format!("{}{}", ctx.pathprefix, fn_));

        // version_compare_relation($new, REL_GT, $old)
        let gt = version_compare_str(ctx.prog, fields.get("Version"), old_version.as_deref())? > 0;
        if gt {
            let old_disp = old_filename.clone().unwrap_or_default();
            warning_msg(
                ctx.prog,
                &format!(
                    "package {} (filename {}) is repeat but newer version; used that one and ignored data from {}!",
                    p, fn_, old_disp
                ),
            );
            packages.get_mut(&p).unwrap().clear();
        } else {
            let old_disp = old_filename.clone().unwrap_or_default();
            warning_msg(
                ctx.prog,
                &format!(
                    "package {} (filename {}) is repeat; ignored that one and using data from {}!",
                    p, fn_, old_disp
                ),
            );
            return Ok(());
        }
    }

    // Filename field warning
    if fields.get("Filename").is_some() {
        warning_msg(
            ctx.prog,
            &format!("package {} (filename {}) has Filename field!", p, fn_),
        );
    }
    fields.set("Filename", Some(format!("{}{}", ctx.pathprefix, fn_)));

    let mut sums = FileSums::default();
    sums.add_from_file(fn_, ctx.checksums, ctx.prog)?;
    for alg in ctx.checksums {
        let lc = alg.to_lowercase();
        if let Some(sum) = sums.get(&lc) {
            if alg == "md5" {
                fields.set("MD5sum", Some(sum.to_string()));
            } else {
                fields.set(alg, Some(sum.to_string()));
            }
        }
    }
    fields.set("Size", Some(sums.size.to_string()));
    if let Some(m) = ctx.medium {
        fields.set("X-Medium", Some(m.to_string()));
    }

    packages.entry(p).or_default().push(fields);
    Ok(())
}

// ---------------------------------------------------------------------------
// getopt — Getopt::Long :config posix_default bundling_values no_ignorecase
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Opts {
    ty: Option<String>,
    arch: Option<String>,
    hash: Option<String>,
    multiversion: bool,
    extra_override: Option<String>,
    medium: Option<String>,
    operands: Vec<String>,
}

/// Getopt::Long errors print an extra blank line before "Use --help"
/// (the warn message itself ends with a newline).
fn usageerr_getopt(prog: &str, msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "{}", report_line(prog, "error", msg));
    let _ = writeln!(std::io::stderr());
    let _ = writeln!(std::io::stderr());
    let _ = writeln!(
        std::io::stderr(),
        "Use --help for program usage information."
    );
    std::process::exit(2);
}

fn print_usage(mut w: impl Write) {
    let _ = writeln!(
        w,
        "Usage: dpkg-scanpackages [<option>…] <binary-path> [<override-file> [<path-prefix>]] > Packages"
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "Options:");
    let _ = writeln!(
        w,
        "  -t, --type <type>        scan for <type> packages (default is 'deb')."
    );
    let _ = writeln!(w, "  -a, --arch <arch>        architecture to scan for.");
    let _ = writeln!(
        w,
        "  -h, --hash <hash-list>   only generate hashes for the specified list."
    );
    let _ = writeln!(
        w,
        "  -m, --multiversion       allow multiple versions of a single package."
    );
    let _ = writeln!(w, "  -e, --extra-override <file>");
    let _ = writeln!(w, "                           use extra override file.");
    let _ = writeln!(
        w,
        "  -M, --medium <medium>    add X-Medium field for dselect media access method"
    );
    let _ = writeln!(w, "  -?, --help               show this help message.");
    let _ = writeln!(w, "      --version            show the version.");
}

fn print_version(prog: &str) {
    println!("Debian {} version 1.22.6.", prog);
}

/// Take the value for a `=s` option: `--opt=` (empty inline) is a
/// missing argument and does NOT consume the next argv; `--opt` with
/// no `=` consumes the next argv literally.
fn take_long_val(
    disp: &str,
    inline: Option<&str>,
    args: &[String],
    i: &mut usize,
    prog: &str,
) -> String {
    match inline {
        Some(v) => {
            if v.is_empty() {
                usageerr_getopt(prog, &format!("Option {} requires an argument", disp));
            }
            v.to_string()
        }
        None => {
            *i += 1;
            if *i >= args.len() {
                usageerr_getopt(prog, &format!("Option {} requires an argument", disp));
            }
            args[*i].clone()
        }
    }
}

/// Set a value option by canonical kind.
fn set_val_opt(o: &mut Opts, kind: &str, val: String) {
    match kind {
        "type" => o.ty = Some(val),
        "arch" => o.arch = Some(val),
        "hash" => o.hash = Some(val),
        "extra-override" => o.extra_override = Some(val),
        "medium" => o.medium = Some(val),
        _ => unreachable!(),
    }
}

/// Single-char "long" option → short option semantics (`--t` == `-t`).
fn short_opt(
    o: &mut Opts,
    c: char,
    inline: Option<&str>,
    args: &[String],
    i: &mut usize,
    prog: &str,
) {
    match c {
        '?' => {
            if inline.is_some() {
                usageerr_getopt(prog, "Option ? does not take an argument");
            }
            print_usage(std::io::stdout());
            std::process::exit(0);
        }
        'm' => {
            if inline.is_some() {
                usageerr_getopt(prog, "Option m does not take an argument");
            }
            o.multiversion = true;
        }
        't' | 'a' | 'h' | 'e' | 'M' => {
            let kind = match c {
                't' => "type",
                'a' => "arch",
                'h' => "hash",
                'e' => "extra-override",
                'M' => "medium",
                _ => unreachable!(),
            };
            let val = match inline {
                Some(v) => {
                    if v.is_empty() {
                        usageerr_getopt(prog, &format!("Option {} requires an argument", c));
                    }
                    v.to_string()
                }
                None => {
                    *i += 1;
                    if *i >= args.len() {
                        usageerr_getopt(prog, &format!("Option {} requires an argument", c));
                    }
                    args[*i].clone()
                }
            };
            set_val_opt(o, kind, val);
        }
        _ => usageerr_getopt(prog, &format!("Unknown option: {}", c)),
    }
}

fn getopt(args: &[String], prog: &str) -> Opts {
    let mut o = Opts::default();
    let mut i = 0usize;
    // require_order (posix_default): first non-option stops parsing
    while i < args.len() {
        let a = &args[i];
        if !a.starts_with('-') || a == "-" {
            o.operands.extend(args[i..].iter().cloned());
            break;
        }
        if a == "--" {
            o.operands.extend(args[i + 1..].iter().cloned());
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, inline) = match long.find('=') {
                Some(p) => (long[..p].to_string(), Some(long[p + 1..].to_string())),
                None => (long.to_string(), None),
            };
            // single-character "long" options resolve to short options
            // (--t == -t, --? == -?, --M == -M).
            if name.chars().count() == 1 {
                let c = name.chars().next().unwrap();
                short_opt(&mut o, c, inline.as_deref(), args, &mut i, prog);
                i += 1;
                continue;
            }
            match name.as_str() {
                "help" => {
                    if inline.is_some() {
                        usageerr_getopt(prog, "Option help does not take an argument");
                    }
                    print_usage(std::io::stdout());
                    std::process::exit(0);
                }
                "version" => {
                    if inline.is_some() {
                        usageerr_getopt(prog, "Option version does not take an argument");
                    }
                    print_version(prog);
                    std::process::exit(0);
                }
                "type" | "arch" | "hash" | "extra-override" | "medium" => {
                    let val = take_long_val(&name, inline.as_deref(), args, &mut i, prog);
                    set_val_opt(&mut o, &name, val);
                }
                "multiversion" => {
                    if inline.is_some() {
                        usageerr_getopt(prog, "Option multiversion does not take an argument");
                    }
                    o.multiversion = true;
                }
                "nomultiversion" => {
                    if inline.is_some() {
                        usageerr_getopt(prog, "Option nomultiversion does not take an argument");
                    }
                    o.multiversion = false;
                }
                _ => usageerr_getopt(prog, &format!("Unknown option: {}", name)),
            }
        } else {
            // short option bundle (bundling_values)
            let chars: Vec<char> = a[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let c = chars[j];
                let rest: String = chars[j + 1..].iter().collect();
                match c {
                    '?' | 'm' => {
                        if !rest.is_empty() {
                            usageerr_getopt(
                                prog,
                                &format!("Option {} does not take an argument", c),
                            );
                        }
                        if c == '?' {
                            print_usage(std::io::stdout());
                            std::process::exit(0);
                        }
                        o.multiversion = true;
                    }
                    't' | 'a' | 'h' | 'e' | 'M' => {
                        let kind = match c {
                            't' => "type",
                            'a' => "arch",
                            'h' => "hash",
                            'e' => "extra-override",
                            'M' => "medium",
                            _ => unreachable!(),
                        };
                        let val = if !rest.is_empty() {
                            rest
                        } else {
                            i += 1;
                            if i >= args.len() {
                                usageerr_getopt(
                                    prog,
                                    &format!("Option {} requires an argument", c),
                                );
                            }
                            args[i].clone()
                        };
                        set_val_opt(&mut o, kind, val);
                        break; // value consumed the rest of the bundle
                    }
                    _ => usageerr_getopt(prog, &format!("Unknown option: {}", c)),
                }
                j += 1;
            }
        }
        i += 1;
    }
    o
}

// ---------------------------------------------------------------------------
// main flow
// ---------------------------------------------------------------------------

pub fn execute(args: &[String]) -> i32 {
    let prog = prog_name(
        args.first()
            .map(|s| s.as_str())
            .unwrap_or("dpkg-scanpackages"),
    );
    let rest: &[String] = if args.len() > 1 { &args[1..] } else { &[] };
    let opts = getopt(rest, &prog);

    if !(1..=3).contains(&opts.operands.len()) {
        usageerr(&prog, "one to three arguments expected");
    }

    let ty = opts.ty.clone().unwrap_or_else(|| "deb".to_string());
    let arch = opts.arch.clone();

    // %hash = map { $_ => 1 } split /,/, $options{hash} // ''
    // (perl hash order is randomized per process; first-seen order is
    // the deterministic equivalent for the supported/unsupported scan).
    let mut hash_keys: Vec<String> = Vec::new();
    let mut hash_seen: HashSet<String> = HashSet::new();
    if let Some(h) = &opts.hash {
        for k in perl_split_comma(h) {
            if hash_seen.insert(k.clone()) {
                hash_keys.push(k);
            }
        }
    }
    for alg in &hash_keys {
        if !checksums_is_supported(alg) {
            usageerr(&prog, &format!("unsupported checksum '{}'", alg));
        }
    }
    let checksums: Vec<String> = if !hash_keys.is_empty() {
        hash_keys
    } else {
        checksums_get_list().iter().map(|s| s.to_string()).collect()
    };

    let binarypath = opts.operands[0].clone();
    let override_ = if opts.operands.len() >= 2 {
        Some(opts.operands[1].clone())
    } else {
        None
    };
    let pathprefix = if opts.operands.len() >= 3 {
        opts.operands[2].clone()
    } else {
        String::new()
    };

    if !std::path::Path::new(&binarypath).exists() {
        let d = error_die(&prog, &format!("binary path {} not found", binarypath));
        warn_die(&prog, &d);
        return die_status();
    }
    if let Some(o) = &override_ {
        if !std::path::Path::new(o).exists() {
            let d = error_die(&prog, &format!("override file {} not found", o));
            warn_die(&prog, &d);
            return die_status();
        }
    }

    // find filter: qr/\.$type$/ or qr/_(?:all|${arch})\.$type$/
    let pattern = match &arch {
        Some(a) => format!("_(?:all|{})\\.{}$", a, ty),
        None => format!("\\.{}$", ty),
    };
    let filter = match Regex::new(&pattern) {
        Ok(r) => r,
        Err(e) => {
            let d = error_die(&prog, &format!("{}", e));
            warn_die(&prog, &d);
            return die_status();
        }
    };

    let mut archives = Vec::new();
    let mut st = FindState {
        seen: HashMap::new(),
    };
    find_archives(&binarypath, &filter, &mut archives, &mut st);

    let mut packages: HashMap<String, Vec<Stanza>> = HashMap::new();
    let mut multi_instances: Vec<String> = Vec::new();
    let ctx = Ctx {
        pathprefix: &pathprefix,
        checksums: &checksums,
        multiversion: opts.multiversion,
        medium: opts.medium.as_deref(),
        prog: &prog,
    };
    for f in &archives {
        if let Err(d) = process_deb(f, &mut packages, &mut multi_instances, &ctx) {
            warn_die(&prog, &d);
            return die_status();
        }
    }

    // load_override / load_override_extra AFTER scanning.
    let mut overridden: HashSet<String> = HashSet::new();
    let mut spurious: Vec<String> = Vec::new();
    let mut changedmaint: Vec<String> = Vec::new();
    let mut samemaint: Vec<String> = Vec::new();
    if let Some(o) = &override_ {
        match load_override(o, &mut packages, &prog) {
            Ok(r) => {
                overridden = r.overridden;
                spurious = r.spurious;
                changedmaint = r.changedmaint;
                samemaint = r.samemaint;
            }
            Err(d) => {
                warn_die(&prog, &d);
                return die_status();
            }
        }
    }
    if let Some(e) = &opts.extra_override {
        if let Err(d) = load_override_extra(e, &mut packages, &prog) {
            warn_die(&prog, &d);
            return die_status();
        }
    }

    // Final output + warnings.
    let mut keys: Vec<&String> = packages.keys().collect();
    keys.sort();

    let mut missingover: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut records_written = 0usize;
    for p in keys {
        if override_.is_some() && !overridden.contains(p.as_str()) {
            missingover.push(p.clone());
        }
        let list = &packages[p.as_str()];
        let mut sorted: Vec<&Stanza> = list.iter().collect();
        // sort { $a->{Version} cmp $b->{Version} } (line 275) — string cmp;
        // an undef Version warns per comparison.
        sorted.sort_by(|a, b| {
            let va = a.get("Version");
            let vb = b.get("Version");
            if va.is_none() || vb.is_none() {
                perl_warn(
                    "/usr/bin/dpkg-scanpackages",
                    275,
                    "Use of uninitialized value in string cmp",
                );
            }
            va.unwrap_or("").cmp(vb.unwrap_or(""))
        });
        for package in sorted {
            out.push_str(&stanza_output(package));
            out.push('\n');
            records_written += 1;
        }
    }

    // print() per package then close(STDOUT)
    {
        let stdout = std::io::stdout();
        let mut w = stdout.lock();
        if let Err(e) = w.write_all(out.as_bytes()).and_then(|_| w.flush()) {
            record_errno(&e);
            let d = error_die(&prog, &format!("couldn't close stdout: {}", errno_string()));
            warn_die(&prog, &d);
            return die_status();
        }
    }

    if !multi_instances.is_empty() {
        warning_msg(
            &prog,
            "Packages with multiple instances but no --multiversion specified:",
        );
        let mut mi = multi_instances.clone();
        mi.sort();
        for m in mi {
            warning_msg(&prog, &m);
        }
    }
    if !changedmaint.is_empty() {
        warning_msg(
            &prog,
            "Packages in override file with incorrect old maintainer value:",
        );
        for m in &changedmaint {
            warning_msg(&prog, m);
        }
    }
    if !samemaint.is_empty() {
        warning_msg(
            &prog,
            "Packages specifying same maintainer as override file:",
        );
        for m in &samemaint {
            warning_msg(&prog, m);
        }
    }
    if !missingover.is_empty() {
        warning_msg(&prog, "Packages in archive but missing from override file:");
        warning_msg(&prog, &format!("  {}", missingover.join(" ")));
    }
    if !spurious.is_empty() {
        warning_msg(&prog, "Packages in override file but not in archive:");
        warning_msg(&prog, &format!("  {}", spurious.join(" ")));
    }

    info_msg(
        &prog,
        &format!("Wrote {} entries to output Packages file.", records_written),
    );
    0
}
