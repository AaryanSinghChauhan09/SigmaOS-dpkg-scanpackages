# SigmaOS-dpkg-scanpackages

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

## See Also

- SigmaOS-lintian — .deb parsing/policy checks (deb.rs)
- SigmaOS-dpkg-buildpackage — package build pipeline
- SigmaOS-reprepro — archive pool layout
