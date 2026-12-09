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

- `parse_deb822` folds continuation lines (one leading ws stripped).
- `extract_control` handles control.tar.gz/.xz/.zst/uncompressed;
  ar parser supports `//` long-name table and `/NNN` references.
- `render_entry` drops control-side synth fields and recomputes them.
- Entries sorted by (Package, Version) like upstream.
