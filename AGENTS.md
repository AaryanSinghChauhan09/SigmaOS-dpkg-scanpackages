# AGENTS.md — SigmaOS-dpkg-scanpackages

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.

## Component notes

- Faithful port of the reference `dpkg-scanpackages` perl script (dpkg
  1.22.x): `File::Find` `follow=>1 follow_skip=>2` archive discovery,
  `dpkg-deb -I <deb> control` subprocess per package, deb822
  `Dpkg::Control` (CTRL_REPO_PKG) parse/output, `Dpkg::Version`
  `REL_GT` repeat detection, `Dpkg::Checksums` md5/sha1/sha256,
  maintainer override files (`old => new`, `//` lists,
  changedmaint/samemaint/spurious/missing warning blocks), `-e`
  extra overrides, `-M` X-Medium, `--multiversion`.
- Getopt::Long `posix_default bundling_values no_ignorecase` quirks
  replicated (`--x` single-char long forms, bundling, `--opt=` rules).
- Diagnostics replicate perl semantics: `use warnings` line numbers,
  `$!` errno model (lazy `-t` tty probe → ENOTTY 25, EOF reads clear,
  `die` exits `$!` else `$?>>8` else 255), `$?` child wait status,
  `DPKG_COLORS` report coloring.
- File::Find details: basename `$_` matching (`.` for top dirs),
  LIFO dir traversal, top-symlink resolution (dir→descend with
  symlink-name prefix, file→resolved absolute name), inode dedup,
  absolute normalized top paths.
- Override/compressed inputs read via external gzip/bzip2/xz/lzma
  like `Dpkg::Compression::FileHandle`; directory reads yield empty.
- Differential-verified: ~200 scenarios byte-identical vs real
  dpkg-scanpackages 1.22.6ubuntu6.6 (stdout/stderr/rc).

## Repository Skill

- Read `.agents/skills/sigmaos-dpkg-scanpackages-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
