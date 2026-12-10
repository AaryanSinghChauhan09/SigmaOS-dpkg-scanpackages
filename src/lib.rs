// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! dpkg-scanpackages-compatible `Packages` index generator.
//!
//! Scans a directory tree for `*.deb` files, extracts each binary
//! package's `control` member (ar archive → `control.tar.{gz,xz,zst,}`),
//! parses it as deb822, adds `Filename:`/`Size:`/`MD5sum:`/`SHA256:`
//! fields computed from the .deb itself, and renders the sorted
//! `Packages` stanza stream dpkg-scanpackages produces.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use md5::{Digest as _, Md5};
use sha1::Sha1;
use sha2::Sha256;
use tar::Archive;
use xz2::read::XzDecoder;
use zstd::stream::read::Decoder as ZstdDecoder;

/// One parsed deb822 field (order-preserving).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Field name (canonical case as found).
    pub name: String,
    /// Field value with continuation lines folded in (newline-separated).
    pub value: String,
}

/// A deb822 paragraph (one package stanza).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stanza {
    /// Ordered fields.
    pub fields: Vec<Field>,
}

impl Stanza {
    /// First value for `name` (case-insensitive).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
            .map(|f| f.value.as_str())
    }
    /// All values for `name`.
    pub fn get_all(&self, name: &str) -> Vec<&str> {
        self.fields
            .iter()
            .filter(|f| f.name.eq_ignore_ascii_case(name))
            .map(|f| f.value.as_str())
            .collect()
    }
    /// Set or replace the first field matching `name` (case-insensitive).
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some(existing) = self
            .fields
            .iter_mut()
            .find(|f| f.name.eq_ignore_ascii_case(name))
        {
            existing.value = value;
        } else {
            self.fields.push(Field {
                name: name.to_string(),
                value,
            });
        }
    }
}

/// Parse deb822 text into stanzas. Continuation lines start with a
/// single space or tab; exactly one leading whitespace char is stripped.
pub fn parse_deb822(text: &str) -> Vec<Stanza> {
    let mut stanzas = Vec::new();
    let mut cur = Stanza::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.fields.is_empty() {
                stanzas.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = cur.fields.last_mut() {
                // strip exactly one leading whitespace char
                let stripped = &line[1..];
                if !last.value.is_empty() {
                    last.value.push('\n');
                }
                last.value.push_str(stripped);
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            cur.fields.push(Field {
                name: name.trim().to_string(),
                value: value.trim().to_string(),
            });
        }
    }
    if !cur.fields.is_empty() {
        stanzas.push(cur);
    }
    stanzas
}

// ---------- .deb extraction ----------

struct ArEntry {
    name: String,
    data: Vec<u8>,
}

/// Minimal System V/GNU `ar` reader: returns member name+data pairs.
fn parse_ar(data: &[u8]) -> Result<Vec<ArEntry>, String> {
    if data.len() < 8 || &data[..8] != b"!<arch>\n" {
        return Err("not an ar archive".into());
    }
    let mut out = Vec::new();
    let mut off = 8usize;
    // GNU long-name table (`//`) for names like `//              `.
    let mut long_names = String::new();
    while off + 60 <= data.len() {
        let hdr = &data[off..off + 60];
        let name_raw = std::str::from_utf8(&hdr[0..16])
            .unwrap_or("")
            .split('\0')
            .next()
            .unwrap_or("");
        let size: usize = std::str::from_utf8(&hdr[48..58])
            .unwrap_or("0")
            .trim()
            .parse()
            .map_err(|_| "bad ar size".to_string())?;
        let body_start = off + 60;
        if body_start + size > data.len() {
            return Err("ar member overruns archive".into());
        }
        let body = &data[body_start..body_start + size];
        let terminated = name_raw.trim_end().to_string();
        let (name, is_long_ref) = if terminated == "//" {
            long_names = String::from_utf8_lossy(body).into_owned();
            (String::new(), false)
        } else if terminated.starts_with('/')
            && terminated[1..].trim().chars().all(|c| c.is_ascii_digit())
        {
            // `/NNN` offset into long-name table (decimal, may have `/` suffix)
            let idx: usize = terminated[1..].trim_end_matches('/').parse().unwrap_or(0);
            let end = long_names[idx..]
                .find('\n')
                .map(|i| idx + i)
                .unwrap_or(long_names.len());
            (long_names[idx..end].trim_end().to_string(), false)
        } else if terminated == "/" || terminated == "//" {
            (String::new(), false)
        } else {
            // strip trailing `/` and spaces (GNU style pads names with `/`)
            (terminated.trim_end_matches('/').trim().to_string(), false)
        };
        let _ = is_long_ref;
        if !name.is_empty() {
            out.push(ArEntry {
                name,
                data: body.to_vec(),
            });
        }
        off = body_start + size + (size & 1); // members are 2-byte aligned
    }
    Ok(out)
}

/// Extract and deb822-parse the `control` member of a .deb.
pub fn extract_control(deb_path: &Path) -> Result<Vec<Stanza>, String> {
    let data = fs::read(deb_path).map_err(|e| format!("read {}: {e}", deb_path.display()))?;
    let members = parse_ar(&data)?;
    let ctrl = members
        .iter()
        .find(|m| {
            m.name == "control.tar.gz"
                || m.name == "control.tar.xz"
                || m.name == "control.tar.zst"
                || m.name == "control.tar"
        })
        .ok_or_else(|| "no control.tar member".to_string())?;
    let tar_bytes: Vec<u8> = match ctrl.name.as_str() {
        "control.tar.gz" => {
            let mut v = Vec::new();
            GzDecoder::new(ctrl.data.as_slice())
                .read_to_end(&mut v)
                .map(|_| v)
        }
        "control.tar.xz" => {
            let mut v = Vec::new();
            XzDecoder::new(ctrl.data.as_slice())
                .read_to_end(&mut v)
                .map(|_| v)
        }
        "control.tar.zst" => {
            let mut v = Vec::new();
            ZstdDecoder::new(ctrl.data.as_slice())
                .map_err(|e| e.to_string())?
                .read_to_end(&mut v)
                .map(|_| v)
        }
        _ => Ok(ctrl.data.clone()),
    }
    .map_err(|e| format!("decompress control.tar: {e}"))?;
    let mut ar = Archive::new(tar_bytes.as_slice());
    extract_control_member(&mut ar)
}

fn extract_control_member(ar: &mut Archive<&[u8]>) -> Result<Vec<Stanza>, String> {
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut e = entry.map_err(|e| e.to_string())?;
        let p = e.path().map_err(|e| e.to_string())?.into_owned();
        if p == Path::new("./control") || p == Path::new("control") {
            let mut s = String::new();
            e.read_to_string(&mut s).map_err(|e| e.to_string())?;
            return Ok(parse_deb822(&s));
        }
    }
    Err("control not found in tar".into())
}

// ---------- index generation ----------

/// One package entry in the Packages index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Parsed control stanza.
    pub stanza: Stanza,
    /// Path of the .deb as scanned (dir-arg-prefixed, `Filename:`).
    pub filename: PathBuf,
    /// Byte size of the .deb.
    pub size: u64,
    /// MD5 hex of the .deb.
    pub md5: String,
    /// SHA1 hex of the .deb.
    pub sha1: String,
    /// SHA256 hex of the .deb.
    pub sha256: String,
}

/// One entry from a Debian `override` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideEntry {
    pub priority: String,
    pub section: String,
    pub maintainer: Option<String>,
}

/// Options controlling `scan_packages_with_options`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOptions {
    /// If set, only include packages matching this architecture or `all`.
    pub arch: Option<String>,
    /// Optional prefix prepended to `Filename:` entries (relative to `root`).
    pub path_prefix: Option<String>,
    /// Package override entries keyed by package name.
    pub overrides: BTreeMap<String, OverrideEntry>,
    /// Allow multiple versions of the same package (default: true).
    pub multiversion: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            arch: None,
            path_prefix: None,
            overrides: BTreeMap::new(),
            multiversion: true,
        }
    }
}

/// Parse a Debian override file (`package priority section [maintainer]`).
pub fn parse_override_file(text: &str) -> BTreeMap<String, OverrideEntry> {
    let mut map = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(pkg) = parts.next() else { continue };
        let Some(priority) = parts.next() else {
            continue;
        };
        let Some(section) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        let maintainer = if rest.is_empty() {
            None
        } else {
            Some(rest.join(" "))
        };
        map.insert(
            pkg.to_string(),
            OverrideEntry {
                priority: priority.to_string(),
                section: section.to_string(),
                maintainer,
            },
        );
    }
    map
}

fn apply_override(stanza: &mut Stanza, ov: &OverrideEntry) {
    if !ov.priority.is_empty() && ov.priority != "-" {
        stanza.set("Priority", ov.priority.clone());
    }
    if !ov.section.is_empty() && ov.section != "-" {
        stanza.set("Section", ov.section.clone());
    }
    if let Some(maint) = &ov.maintainer {
        if let Some((old, new)) = maint.split_once("=>") {
            let old = old.trim();
            let new = new.trim();
            if stanza.get("Maintainer").is_some_and(|m| m.trim() == old) {
                stanza.set("Maintainer", new.to_string());
            }
        } else {
            stanza.set("Maintainer", maint.clone());
        }
    }
}

/// Scan `root` recursively for `*.deb`, extract control + checksums.
pub fn scan_packages(root: &Path) -> Result<Vec<IndexEntry>, String> {
    scan_packages_with_options(root, &ScanOptions::default())
}

/// Scan `root` recursively for `*.deb` with architecture filtering and override injection.
pub fn scan_packages_with_options(
    root: &Path,
    opts: &ScanOptions,
) -> Result<Vec<IndexEntry>, String> {
    if !root.is_dir() {
        return Err(format!("not a directory: {}", root.display()));
    }
    let mut debs = Vec::new();
    collect_debs(root, root, &mut debs).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for (abs, rel) in debs {
        let data = fs::read(&abs).map_err(|e| e.to_string())?;
        let stanza = extract_control(&abs)?;
        let mut stanza = stanza.into_iter().next().unwrap_or_default();
        if let Some(target_arch) = &opts.arch {
            let pkg_arch = stanza.get("Architecture").unwrap_or("");
            if pkg_arch != target_arch && pkg_arch != "all" {
                continue;
            }
        }
        if let Some(pkg_name) = stanza.get("Package").map(str::to_string) {
            if let Some(ov) = opts.overrides.get(&pkg_name) {
                apply_override(&mut stanza, ov);
            }
        }
        let filename = match &opts.path_prefix {
            Some(prefix) if !prefix.is_empty() => Path::new(prefix).join(&rel),
            _ => abs,
        };
        let md5 = format!("{:x}", Md5::digest(&data));
        let sha1 = format!("{:x}", Sha1::digest(&data));
        let sha256 = format!("{:x}", Sha256::digest(&data));
        entries.push(IndexEntry {
            stanza,
            filename,
            size: data.len() as u64,
            md5,
            sha1,
            sha256,
        });
    }
    entries.sort_by(|a, b| {
        let ka = (
            a.stanza.get("Package").unwrap_or("").to_string(),
            a.stanza.get("Version").unwrap_or("").to_string(),
        );
        let kb = (
            b.stanza.get("Package").unwrap_or("").to_string(),
            b.stanza.get("Version").unwrap_or("").to_string(),
        );
        ka.cmp(&kb)
    });
    if !opts.multiversion {
        let mut seen = std::collections::BTreeSet::new();
        entries.retain(|e| {
            let pkg = e.stanza.get("Package").unwrap_or("").to_string();
            seen.insert(pkg)
        });
    }
    Ok(entries)
}

fn collect_debs(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_debs(root, &path, out)?;
        } else if ft.is_file() && name.ends_with(".deb") {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            out.push((path, rel));
        }
    }
    Ok(())
}

/// Fields scanpackages synthesizes (never copied from control).
const SYNTH_FIELDS: &[&str] = &["Filename", "Size", "MD5sum", "SHA1", "SHA256"];

/// Render one `Packages` stanza for an entry. Synthesized fields are
/// inserted before the first `Section`/`Description` field, matching
/// dpkg-scanpackages ordering.
pub fn render_entry(e: &IndexEntry) -> String {
    let mut body = String::new();
    let mut inserted = false;
    for f in &e.stanza.fields {
        if !inserted
            && (f.name.eq_ignore_ascii_case("Section")
                || f.name.eq_ignore_ascii_case("Description"))
        {
            body.push_str(&format!("Filename: {}\n", e.filename.display()));
            body.push_str(&format!("Size: {}\n", e.size));
            body.push_str(&format!("MD5sum: {}\n", e.md5));
            body.push_str(&format!("SHA1: {}\n", e.sha1));
            body.push_str(&format!("SHA256: {}\n", e.sha256));
            inserted = true;
        }
        if SYNTH_FIELDS.contains(&f.name.as_str()) {
            continue; // recompute below
        }
        body.push_str(&f.name);
        body.push_str(": ");
        // fold continuation lines with leading space
        let mut lines = f.value.split('\n');
        if let Some(first) = lines.next() {
            body.push_str(first);
        }
        for l in lines {
            body.push('\n');
            body.push(' ');
            body.push_str(l);
        }
        body.push('\n');
    }
    if !inserted {
        body.push_str(&format!("Filename: {}\n", e.filename.display()));
        body.push_str(&format!("Size: {}\n", e.size));
        body.push_str(&format!("MD5sum: {}\n", e.md5));
        body.push_str(&format!("SHA1: {}\n", e.sha1));
        body.push_str(&format!("SHA256: {}\n", e.sha256));
    }
    body.push('\n');
    body
}

/// Render the whole `Packages` index.
pub fn render_packages(entries: &[IndexEntry]) -> String {
    let mut s = String::new();
    for e in entries {
        s.push_str(&render_entry(e));
    }
    s
}

/// Field-value lookup map for a stanza (case-insensitive keys, last wins).
pub fn stanza_map(stanza: &Stanza) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for f in &stanza.fields {
        m.insert(f.name.to_ascii_lowercase(), f.value.clone());
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic_stanza() {
        let text = "Package: foo\nVersion: 1.0-1\nDescription: short\n long line\n\nPackage: bar\nVersion: 2.0\n";
        let stanzas = parse_deb822(text);
        assert_eq!(stanzas.len(), 2);
        assert_eq!(stanzas[0].get("Package"), Some("foo"));
        assert_eq!(stanzas[0].get("Description"), Some("short\nlong line"));
        assert_eq!(stanzas[1].get("Version"), Some("2.0"));
    }

    #[test]
    fn parse_ignores_comments_and_blanks() {
        let text = "# comment\n\nPackage: a\n\n\nPackage: b\n";
        let stanzas = parse_deb822(text);
        assert_eq!(stanzas.len(), 2);
    }

    #[test]
    fn get_all_multivalue() {
        let text = "Package: x\nDepends: a\nDepends: b\n";
        let s = &parse_deb822(text)[0];
        assert_eq!(s.get_all("Depends"), vec!["a", "b"]);
    }

    /// Build a minimal .deb (ar + control.tar.gz + data.tar.gz) for tests.
    fn make_deb(dir: &Path, name: &str, control: &str) -> PathBuf {
        use std::io::Write;
        // build control tar in memory
        let mut tarbuf = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tarbuf);
            let mut h = tar::Header::new_gnu();
            h.set_size(control.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "./control", control.as_bytes())
                .unwrap();
            b.finish().unwrap();
        }
        let mut gz = Vec::new();
        {
            let mut e = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
            e.write_all(&tarbuf).unwrap();
            e.finish().unwrap();
        }
        // ar archive: control.tar.gz then data.tar.gz (empty tar)
        let mut ar = Vec::new();
        ar.extend_from_slice(b"!<arch>\n");
        let mut data_tgz = Vec::new();
        {
            let mut e =
                flate2::write::GzEncoder::new(&mut data_tgz, flate2::Compression::default());
            e.write_all(&[0u8; 1024]).unwrap();
            e.finish().unwrap();
        }
        for (mname, body) in [("control.tar.gz", &gz), ("data.tar.gz", &data_tgz)] {
            let mut hdr = [0u8; 60];
            let n = mname.as_bytes();
            hdr[..n.len()].copy_from_slice(n);
            hdr[16..28].copy_from_slice(b"0           ");
            hdr[28..34].copy_from_slice(b"0     ");
            hdr[34..40].copy_from_slice(b"0     ");
            hdr[40..48].copy_from_slice(b"100644  ");
            let sz = format!("{:<10}", body.len());
            hdr[48..58].copy_from_slice(sz.as_bytes());
            hdr[58..60].copy_from_slice(b"`\n");
            ar.extend_from_slice(&hdr);
            ar.extend_from_slice(body);
            if body.len() % 2 == 1 {
                ar.push(b'\n');
            }
        }
        let path = dir.join(name);
        fs::write(&path, &ar).unwrap();
        path
    }

    #[test]
    fn scan_and_render_packages() {
        let d = tempfile::tempdir().unwrap();
        let control = "Package: foo\nVersion: 1.0-1\nArchitecture: amd64\nMaintainer: A <a@b>\nDescription: test pkg\n";
        make_deb(d.path(), "foo_1.0-1_amd64.deb", control);
        let control2 = "Package: bar\nVersion: 2.0-1\nArchitecture: all\nMaintainer: B <b@c>\n";
        make_deb(d.path(), "bar_2.0-1_all.deb", control2);
        let entries = scan_packages(d.path()).unwrap();
        assert_eq!(entries.len(), 2);
        // sorted by package name
        assert_eq!(entries[0].stanza.get("Package"), Some("bar"));
        assert_eq!(entries[1].stanza.get("Package"), Some("foo"));
        let out = render_packages(&entries);
        assert!(out.contains("Package: bar\n"));
        assert!(out.contains("Filename: "));
        assert!(out.contains("bar_2.0-1_all.deb\n"));
        assert!(out.contains("MD5sum: "));
        assert!(out.contains("SHA1: "));
        assert!(out.contains("SHA256: "));
        assert!(out.contains("Size: "));
        // re-parse rendered index
        let stanzas = parse_deb822(&out);
        assert_eq!(stanzas.len(), 2);
        assert!(stanzas.iter().all(|s| s.get("Filename").is_some()));
    }

    #[test]
    fn ar_parser_roundtrip() {
        // smoke: our make_deb output parses
        let d = tempfile::tempdir().unwrap();
        let control = "Package: x\nVersion: 1\n";
        let p = make_deb(d.path(), "x.deb", control);
        let data = fs::read(&p).unwrap();
        let members = parse_ar(&data).unwrap();
        let names: Vec<_> = members.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"control.tar.gz"));
        assert!(names.contains(&"data.tar.gz"));
        let stanzas = extract_control(&p).unwrap();
        assert_eq!(stanzas[0].get("Package"), Some("x"));
    }

    #[test]
    fn render_entry_folds_multiline() {
        let d = tempfile::tempdir().unwrap();
        let control = "Package: y\nVersion: 1\nDescription: short\n cont1\n cont2\n";
        let _p = make_deb(d.path(), "y.deb", control);
        let entries = scan_packages(d.path()).unwrap();
        assert_eq!(entries.len(), 1);
        let out = render_entry(&entries[0]);
        assert!(out.contains("Description: short\n cont1\n cont2\n"));
    }

    #[test]
    fn override_file_injects_priority_section_and_maintainer_aaa() {
        // Arrange
        let d = tempfile::tempdir().unwrap();
        make_deb(
            d.path(),
            "foo_1.0_amd64.deb",
            "Package: foo\nVersion: 1.0\nArchitecture: amd64\nMaintainer: Old <old@ex>\nDescription: d\n",
        );
        let ov_text = "# comment\nfoo required utils New Maint <new@ex>\n";
        let opts = ScanOptions {
            overrides: parse_override_file(ov_text),
            ..Default::default()
        };

        // Act
        let entries = scan_packages_with_options(d.path(), &opts).unwrap();

        // Assert
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].stanza.get("Priority"), Some("required"));
        assert_eq!(entries[0].stanza.get("Section"), Some("utils"));
        assert_eq!(
            entries[0].stanza.get("Maintainer"),
            Some("New Maint <new@ex>")
        );
    }

    #[test]
    fn arch_filter_keeps_matching_and_all_aaa() {
        // Arrange
        let d = tempfile::tempdir().unwrap();
        make_deb(
            d.path(),
            "a_1.0_amd64.deb",
            "Package: a\nVersion: 1.0\nArchitecture: amd64\n",
        );
        make_deb(
            d.path(),
            "b_1.0_arm64.deb",
            "Package: b\nVersion: 1.0\nArchitecture: arm64\n",
        );
        make_deb(
            d.path(),
            "c_1.0_all.deb",
            "Package: c\nVersion: 1.0\nArchitecture: all\n",
        );
        let opts = ScanOptions {
            arch: Some("arm64".into()),
            ..Default::default()
        };

        // Act
        let entries = scan_packages_with_options(d.path(), &opts).unwrap();

        // Assert
        let names: Vec<_> = entries
            .iter()
            .filter_map(|e| e.stanza.get("Package"))
            .collect();
        assert_eq!(names, vec!["b", "c"]);
    }
}
