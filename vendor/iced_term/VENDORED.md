# iced_term 0.8.0, vendored

A copy of [iced_term](https://github.com/Harzu/iced_term) 0.8.0 (MIT, see `LICENSE`),
taken from its crates.io package, with a small patch. The app's `Cargo.toml` points
`iced_term` here with `[patch.crates-io]`.

Why: 0.8.0 keeps the scroll position private, so the app couldn't draw a scrollbar for
the terminal.

## The patch

Every change is marked with a `git-reviewer:` comment.

- `src/terminal.rs`: `ScrollState` (how far the view is scrolled back, how much history
  there is, how many lines the screen shows) and `Terminal::scroll_state`.
- `src/backend.rs`: `Backend::scroll_state`, read from the last synced grid.
- `src/lib.rs`: exports `ScrollState`.

Left out of the copy: the package's `docs/` (the README's images), `Cargo.lock`,
`CHANGELOG.md` and `Cargo.toml.orig`.

## Updating

Copy the new version's package (from `~/.cargo/registry/src/*/iced_term-<version>`) over
this folder, put the patch back, and bump both version requirements in the app's
`Cargo.toml`. If upstream has added a way to read the scroll position, drop the patch,
and this folder with it.
