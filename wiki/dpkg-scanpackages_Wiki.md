# SigmaOS-dpkg-scanpackages Component Wiki

dpkg-scanpackages-compatible Packages index generator: File::Find .deb discovery, dpkg-deb control extraction, checksums, maintainer overrides, multiversion

## Overview

SigmaOS-dpkg-scanpackages is a SigmaOS component. **Kind:** library · **Category:** packaging

**Provides:** `dpkg-scanpackages`, `sigmaos-dpkg-scanpackages`

**Depends on:** (none)

**License:** GPL-3.0-or-later · **Maturity:** stable

**Test evidence:** cargo test: 8 AAA CLI tests green; clippy -D warnings clean; fmt clean; differential-verified ~200 scenarios byte-identical vs real dpkg-scanpackages 1.22.6ubuntu6.6; tests/build-deb.sh: dpkg-deb pack + --help

## Engineering principles

SigmaOS components follow fleet-wide rules: single responsibility,
fail-fast errors, secure defaults, SOLID/GRASP, DRY/KISS/YAGNI,
AAA + FIRST testing, SigmaOS identity only, GPL-3.0-or-later, and
`#![forbid(unsafe_code)]` outside kernel/driver modules.

## Development & verification

Run the build/test/lint gates before committing:

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

See `AGENTS.md` and `COMPONENT.toml` for the full contract and agent rules.

## Roadmap

**Next milestone:** dpkg-genchanges / dpkg-gencontrol / dpkg-distaddfile parity ports

## See Also

- [Home](Home.md)
- [SigmaOS connector](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet registry and hub

---

*This page summarizes registry metadata; implementation details are established from the component repository's source, CI, and release evidence.*
