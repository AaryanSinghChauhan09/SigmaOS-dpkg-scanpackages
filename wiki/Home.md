# SigmaOS-dpkg-scanpackages

dpkg-scanpackages-compatible Packages index generator: File::Find .deb discovery, dpkg-deb control extraction, checksums, maintainer overrides, multiversion

**Status:** Stable · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `dpkg-scanpackages`, `sigmaos-dpkg-scanpackages`
- **Depends on:** none declared
- **Test evidence:** `cargo test: 8 AAA CLI tests green; clippy -D warnings clean; fmt clean; differential-verified ~200 scenarios byte-identical vs real dpkg-scanpackages 1.22.6ubuntu6.6; tests/build-deb.sh: dpkg-deb pack + --help`
- **Next milestone:** dpkg-genchanges / dpkg-gencontrol / dpkg-distaddfile parity ports

## Overview

Category: packaging
Kind: library
Language: Rust

`dpkg-scanpackages`-compatible `Packages` index generator. Scans a
directory tree for `*.deb` files, extracts each package's `control`
member (System V/GNU `ar` → `control.tar.{gz,xz,zst,}` → tar →
`./control`), parses it as deb822, and emits sorted stanzas with
synthesized `Filename:`/`Size:`/`MD5sum:`/`SHA256:` fields.

## Usage

```sh
dpkg-scanpackages binary-dir [override-file] > Packages
```

## Library

`parse_deb822`, `parse_ar`(internal), `extract_control`, `scan_packages`,
`render_entry`, `render_packages`, `stanza_map`, `IndexEntry`, `Stanza`.

## Packaging

`scripts/build-deb.sh` builds the binary with cargo and packs it as
`sigmaos-dpkg-scanpackages_<ver>_<arch>.deb` via `dpkg-deb` for the
SigmaOS Debian overlay (`SigmaOS-pkgs-deb`, suite `trixie-sigmaos`).
The binary installs as `/usr/bin/sigmaos-dpkg-scanpackages` —
deliberately **not** `/usr/bin/dpkg-scanpackages` — so it cannot
collide with `dpkg-dev`. Depends: `dpkg` (uses `dpkg-deb`).
`tests/build-deb.sh` verifies the package. Flags: `--debug`,
`--output=DIR`, `--version=VER` (default `0.1.0-1` from `Cargo.toml`).

## What's next

- Declared next milestone: dpkg-genchanges / dpkg-gencontrol / dpkg-distaddfile parity ports
- Regression-watch: keep parity audits green, respond to fleet issues, and document behavior changes in `wiki/`.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

## See Also

- SigmaOS-lintian — .deb parsing/policy checks (deb.rs)
- SigmaOS-dpkg-buildpackage — package build pipeline
- SigmaOS-reprepro — archive pool layout

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-dpkg-scanpackages)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
