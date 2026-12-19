---
name: sigmaos-dpkg-scanpackages-maintenance
description: "Maintain SigmaOS-dpkg-scanpackages (packaging): dpkg-scanpackages-compatible Packages index generator: File::Find .deb discovery, dpkg-deb control extraction, checksums, maintainer overrides, multiversion"
---

# SigmaOS-dpkg-scanpackages Maintenance & Parity Skill

Use this skill whenever modifying `SigmaOS-dpkg-scanpackages` code, manifests, tests, or documentation.

## 1. Current Component Status (Observed)

- **Component:** `SigmaOS-dpkg-scanpackages` · **Version:** `0.1.0` · **Category:** `packaging` · **Maturity:** `stable`
- **Primary Language:** `Rust` · **Source Files:** 2 (2083 non-empty LOC) · **Dedicated Test Files:** 1
- **Rust Safety Guard (`#![forbid(unsafe_code)]`):** Yes
- **Provides:** `dpkg-scanpackages`, `sigmaos-dpkg-scanpackages`
- **Depends On:** None declared
- **Test Evidence:** cargo test: 8 AAA CLI tests green; clippy -D warnings clean; fmt clean; differential-verified ~200 scenarios byte-identical vs real dpkg-scanpackages 1.22.6ubuntu6.6; `tests/build-deb.sh` green — installs as `/usr/bin/sigmaos-dpkg-scanpackages` (never `/usr/bin/dpkg-scanpackages`, dpkg-dev collision); Depends: dpkg
- **Next Milestone:** dpkg-genchanges / dpkg-gencontrol / dpkg-distaddfile parity ports

## 2. Source of Truth

- `COMPONENT.toml`: component contract (`provides`, `depends_on`), version, and maturity.
- `STATUS.md` & `wiki/`: current working status, connections, and dated roadmap.
- `tools-sigmaos.sh`: fleet interconnect hook.
- Key source files: `src/lib.rs`, `src/main.rs`

## 3. Domain Rules & Open-Source OS Parity (Package Management & Distro Parity)

- **Competitor Parity Benchmarks (Internal Reference Only):** Arch pacman/libalpm + AUR, Debian dpkg/apt/deb822, NixOS declarative manifests, Fedora dnf, openSUSE zypper, FreeBSD pkg.
- **SigmaOS Core Mandates:**
  - **No Demo & No Stub:** ship real, tested code; never leave `todo!()` or dummy outputs.
  - **SigmaOS Identity Only:** never leak upstream/external project names into shipped code, comments, or UI. Maintain `GPL-3.0-or-later`.
  - **SOLID, GRASP & Systems Discipline:** Single Responsibility, Interface Segregation, Separation of Mechanism & Policy, Fail-Fast, Secure Defaults, DRY/KISS/YAGNI.
  - **Git & Security Hygiene:** single `main` branch (feature branches only for isolated tests, merged after passing), zero hardcoded secrets, no stale tags/releases.
- **Domain-Specific Rules:**
  - Validate package names, versions, architectures, and archive paths; reject `/` or `..` path traversal and untrusted symlinks.
  - Never bypass cryptographic signature or checksum verification by default.
  - Use atomic temp-file + fsync + rename for package database and state mutations with RAII rollback on error.
  - Preserve `sigmaos-pm` dispatcher compatibility and fallback bridges across Arch/Debian/RHEL/SUSE/Nix/BSD.

## 4. Known Gaps & Competitor Parity Checklist

- [ ] Verify lockfile/manifest parsing, checksum validation, and failure-path tests.
- [ ] Maintain CLI flag parity (`--dry-run`, `--arch`, `--json`, `-h/--help`).
- [ ] Keep `COMPONENT.toml` `[contract]` `provides`/`depends_on` synced with `SigmaOS/COMPONENTS.toml`.

## 5. Mandatory Verification Gate

Run these checks before committing or marking any change done (never report a check as passing unless run on the final tree):

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build
cargo test
```

When `[contract]` (`provides` or `depends_on`) changes, also run `make verify` in `SigmaOS`.
