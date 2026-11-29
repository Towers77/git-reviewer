# Git Reviewer

A lightweight desktop app for reviewing and committing changes across many git repos and
their worktrees, in a single window. It's modeled on VS Code's Source Control panel, for
people whose work spans several repos at once, without keeping an editor window open for
each one.

Runs on Windows, macOS (Apple silicon) and Linux (x64). Built in Rust with
[iced](https://iced.rs).

## Features

- **Every repo in one sidebar.** Point the app at a folder: each repo directly inside it
  shows up with its worktrees, under a colored badge you can change. Repos you're not
  using can be archived into a collapsible section at the bottom.
- **Changes like in VS Code:** staged and unstaged changes, stage or unstage per file,
  discard with a confirmation, and commit with `Ctrl+Enter` (`⌘+Enter` on macOS).
- **Whole-file diffs** with the changes inline, a line-number gutter that stays in place
  when you scroll sideways, and syntax highlighting in Catppuccin's colors. The arrows in
  the diff's header (or `Alt+F5` and `Shift+Alt+F5`) jump to the next or previous change.
- **Select and copy:** drag across a diff's code to select it and copy it with `Ctrl+C`
  (`⌘+C` on macOS), without the line numbers. Error messages can be selected and copied
  too.
- **Merge conflicts:** conflicted files get their own Merge Changes group, and open with
  each side of every conflict tinted. Mark a file resolved with +, commit the merge, or
  abort it.
- **A terminal per worktree:** the terminal button in the changes header (or `` Ctrl+` ``)
  opens your shell in that worktree, in a panel below the diff that you can resize or fold
  away.
- **Themes:** a neutral dark theme by default, or Catppuccin's flavors. The palette button
  in the top bar picks a preset, any background and text color, and the accent; every
  other shade follows them.
- **Remote work:** fetch all repos, sync, and publish a branch, with a confirmation once
  it's done. Remove a worktree, or delete a branch once it's fully merged into its base.
- **Auto-refresh:** files are watched, so changes made in an editor or the terminal show
  up on their own.
- **Resizable panels**, with widths remembered across restarts.

Git Reviewer runs the `git` command-line tool for everything it does, so your hooks,
commit signing, credential helpers and git config behave exactly as they do in the
terminal.

## Install

Download the latest version from the
[Releases page](https://github.com/Towers77/git-reviewer/releases):

| Platform              | File                                    |
| --------------------- | --------------------------------------- |
| macOS (Apple silicon) | `git-reviewer-<version>-macos-arm64.zip` |
| Windows (x64)         | `git-reviewer-<version>-windows-x64.exe` |
| Linux (x64)           | `git-reviewer-<version>-linux-x64.tar.gz` |

You need [git](https://git-scm.com) installed and on your `PATH`. On macOS, the git that
comes with Xcode's command-line tools works.

The builds aren't code-signed, so each OS warns you the first time:

- **macOS:** unzip, then move **Git Reviewer** into **Applications** and open it. macOS
  blocks it the first time. Go to **System Settings → Privacy & Security**, scroll down,
  click **Open Anyway** and confirm. Each new version asks once more.
- **Windows:** run the `.exe`. If SmartScreen says "Windows protected your PC", click
  **More info → Run anyway**.

On **Linux**, extract it and run its install script, which puts **Git Reviewer** in your
app menu (the files go in `~/.local`):

```sh
tar -xzf git-reviewer-<version>-linux-x64.tar.gz
./git-reviewer-<version>-linux-x64/install.sh
```

`install.sh --uninstall` removes it again. Or skip the script and run `bin/git-reviewer`
from the extracted folder. It needs glibc 2.35
or newer (Ubuntu 22.04, Debian 12, Fedora 36 or later). **Choose folder…** opens your
desktop's folder picker through xdg-desktop-portal, which GNOME, KDE, Cinnamon and most
other desktops come with.

To update, quit the app and replace it with the new download. Your settings are kept.

## Getting started

On first launch, click **Choose folder…** and pick the folder that holds your repos (for
example `~/repos`). Every git repo directly inside it appears in the sidebar. The app
remembers the folder, and you can change it later from the top bar.

You can also pass the folder on the command line, e.g. `git-reviewer ~/repos`.

## Configuration

Settings live in `config.toml`:

| OS      | Folder                                     |
| ------- | ------------------------------------------ |
| Windows | `%APPDATA%\git-reviewer\`                  |
| macOS   | `~/Library/Application Support/git-reviewer/` |
| Linux   | `~/.config/git-reviewer/`                  |

```toml
root = "C:\\Users\\me\\repos"     # the folder whose repos the app shows

[bases]                            # optional: compare a repo against this branch
web-client = "origin/development"  # instead of its origin/HEAD
```

A branch can only be deleted from the app once it's fully merged into its base, which is
`origin/HEAD` (the remote's default branch) unless `[bases]` names another. The key is the
repo's folder name.

The same folder holds `state.toml`, where the app remembers panel widths, the terminal's
height, archived repos, repo colors and the theme on its own. You don't need to edit it.

## Building from source

You need a stable [Rust toolchain](https://rustup.rs) (edition 2024).

```sh
git clone https://github.com/Towers77/git-reviewer.git
cd git-reviewer
cargo run --release -- ~/repos
```

On Linux, no libraries beyond a C linker are needed to build: X11, Wayland and the GPU
drivers are loaded when the app starts.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.

Bundled assets keep their own licenses:

- the Fira Code and Inter fonts: SIL Open Font License, in `assets/fonts/`;
- the Lucide icons: ISC, in `assets/icons/Lucide-LICENSE.txt`;
- the Catppuccin file icons: MIT, in `assets/icons/files/LICENSE`;
- the Catppuccin Mocha and Latte syntax themes: MIT, in `assets/themes/Catppuccin-MIT.txt`.

The terminal is a patched copy of [iced_term](https://github.com/Harzu/iced_term) (MIT, in
`vendor/iced_term/LICENSE`); `vendor/iced_term/VENDORED.md` lists the changes.
