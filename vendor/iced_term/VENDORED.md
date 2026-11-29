# iced_term 0.8.0, vendored

A copy of [iced_term](https://github.com/Harzu/iced_term) 0.8.0 (MIT, see `LICENSE`),
taken from its crates.io package, with a small patch. The app's `Cargo.toml` points
`iced_term` here with `[patch.crates-io]`.

Why: 0.8.0 keeps the scroll position private, so the app couldn't draw a scrollbar for
the terminal; and it draws text cell by cell, so Fira Code's ligatures never formed.

## The patch

Every change is marked with a `git-reviewer:` comment.

- `src/terminal.rs`: `ScrollState` (how far the view is scrolled back, how much history
  there is, how many lines the screen shows) and `Terminal::scroll_state`.
- `src/backend.rs`: `Backend::scroll_state`, read from the last synced grid.
- `src/lib.rs`: exports `ScrollState`.
- `src/view.rs`: plain ASCII is drawn in runs (`TextRun`: neighbouring cells on a line
  with the same color and font, as one text) instead of one text per cell, so ligatures
  form. The cursor's cell and every other character (wide ones, emoji) are still drawn
  on their own, in their cell.
- `src/view.rs`: the copy key (Ctrl+Shift+C, or Cmd+C on macOS) is captured like every
  other key the terminal uses. It sends nothing to the shell, so it wasn't, and the
  app's own Ctrl/Cmd+C (copy the diff's selection) then ran too, replacing what was
  just copied.
- `src/backend.rs`: the PTY is told its size only when it changes (`Backend::pty_size`).
  Every command ends with a resize, and on Windows even a same-size one makes ConPTY
  redraw the whole screen: that wiped a selection within 100 ms, so nothing could be
  selected, and redrew the screen on every key typed.

Left out of the copy: the package's `docs/` (the README's images), `Cargo.lock`,
`CHANGELOG.md` and `Cargo.toml.orig`.

## Updating

Copy the new version's package (from `~/.cargo/registry/src/*/iced_term-<version>`) over
this folder, put the patch back, and bump both version requirements in the app's
`Cargo.toml`. If upstream has added a way to read the scroll position, drop the patch,
and this folder with it.
