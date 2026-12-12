# Vendored `rsplay`

This directory contains an unmodified copy of the `rsplay` crate so that
`LiTunes` builds from a fresh clone without requiring a sibling `../rsplay`
checkout.

- **Upstream:** <https://github.com/iDescriptor/rsplay>
- **Commit:** `44f559c8119b07ba9ca3fd274b9b6a29f3fe7c1d`
- **License:** `GPL-3.0-or-later` (see `LICENSE`); compatible with the
  `GPL-3.0-or-later` license of `LiTunes`.

To update: replace the contents of this directory with the tracked files from
the desired upstream commit, then run `cargo build --workspace` and
`cargo test --workspace` from the repository root.

Do not edit these files locally; make upstream changes and re-vendor instead.
