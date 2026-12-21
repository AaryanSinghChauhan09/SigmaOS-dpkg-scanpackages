# Changelog

## Unreleased

### Added

- ship changelog.Debian.gz in .deb payload (2026-12-20, `64589f0`)
- dpkg-deb packaging for the SigmaOS Debian overlay (2026-12-19, `0e167ad`)
- implement override-file injection, -a/-A/--arch filtering, path-prefix, and AAA CLI tests (2026-12-10, `81f1065`)

### Fixed

- strip ELF payload and repair changelog test (2026-12-20, `0a650dd`)
- reference common-licenses/GPL-3 in copyright (2026-12-20, `2d919bd`)
- mark tools-sigmaos.sh executable (2026-12-10, `826903a`)

### Changed

- Port dpkg-scanpackages faithfully to upstream perl semantics (2026-12-15, `b188e8d`)
- dpkg-scanpackages: Packages index generator, byte-identical vs dpkg 1.22 (2026-12-09, `2cb9da0`)
