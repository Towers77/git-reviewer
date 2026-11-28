//! The embedded terminal: a shell running in a worktree's folder, drawn below the diff
//! by `iced_term` (alacritty's terminal emulator in an iced widget).
//!
//! Step 1 is a test build: one shell, opened with Ctrl+` in the selected worktree, at a
//! fixed height. The panel, one shell per worktree and the header button come next.

use std::collections::HashMap;
use std::path::Path;

use iced::keyboard::{
    self,
    key::{Code, Physical},
};
use iced::{Subscription, Task};
use iced_term::actions::Action;
use iced_term::settings::{BackendSettings, FontSettings, Settings};
use iced_term::{Terminal, TerminalView};

use super::{App, Message};
use crate::theme::{fonts, text_sizes};

/// The panel's height until it can be dragged.
pub(super) const TEST_HEIGHT: f32 = 300.0;

impl App {
    /// Opens a shell in the selected worktree, or ends the one that's open.
    pub(super) fn toggle_terminal(&mut self) -> Task<Message> {
        if let Some(terminal) = self.terminal.take() {
            return self.end_terminal(terminal);
        }
        let Some(folder) = self.selected_worktree_path.clone() else {
            return Task::none();
        };
        // A new id for every shell: iced_term's subscription is known by its id alone,
        // so a shell opened right after one ended (before iced next compares
        // subscriptions) would otherwise be handed the ended one's output stream.
        self.last_terminal_id += 1;
        match Terminal::new(self.last_terminal_id, settings(&folder)) {
            Ok(terminal) => {
                let focus = TerminalView::focus(terminal.widget_id().clone());
                self.terminal = Some(terminal);
                focus
            }
            Err(err) => {
                self.show_error(super::AppError::Message(format!(
                    "Couldn't start a shell: {err}"
                )));
                Task::none()
            }
        }
    }

    /// Something from the terminal: a key typed, a resize, output from the shell.
    pub(super) fn terminal_event(&mut self, event: iced_term::Event) -> Task<Message> {
        let Some(terminal) = &mut self.terminal else {
            return Task::none();
        };
        let iced_term::Event::BackendCall(_, command) = event;
        let action = terminal.handle(iced_term::Command::ProxyToBackend(command));
        // The shell exited (`exit`): its panel goes too.
        if action == Action::Shutdown
            && let Some(terminal) = self.terminal.take()
        {
            return self.end_terminal(terminal);
        }
        Task::none()
    }

    /// Ends a shell that's no longer shown, in two steps. Its output stream (its
    /// `subscription`) must stop first: dropped while that stream runs, it would spin
    /// forever on the closed channel (iced_term's stream loops on `None` once the shell
    /// has exited). iced stops a subscription right after the `update` that left it out,
    /// so the terminal itself is dropped by the message that follows,
    /// `Message::TerminalsEnded`, which ends the shell if it's still running.
    fn end_terminal(&mut self, terminal: Terminal) -> Task<Message> {
        self.ended_terminals.push(terminal);
        Task::done(Message::TerminalsEnded)
    }
}

/// How the shell is started: in `folder`, in Fira Code like the diff.
fn settings(folder: &Path) -> Settings {
    let (program, args) = shell();
    Settings {
        font: FontSettings {
            size: text_sizes::SMALL,
            font_type: fonts::MONO,
            ..FontSettings::default()
        },
        backend: BackendSettings {
            program,
            args,
            env: HashMap::new(),
            working_directory: Some(folder.to_path_buf()),
        },
        ..Settings::default()
    }
}

/// The user's shell and its arguments, as VS Code picks them: PowerShell on Windows
/// (`pwsh`, PowerShell 7, when it's on PATH, else the Windows PowerShell every Windows
/// has); `$SHELL` elsewhere, falling back to `/bin/sh`. On macOS it's a login shell,
/// as in Terminal.app: an app opened from the Dock doesn't get the PATH the shell's
/// profile sets up.
fn shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        let program = if on_path("pwsh.exe") {
            "pwsh.exe"
        } else {
            "powershell.exe"
        };
        return (program.to_string(), Vec::new());
    }
    let program = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_string());
    let args = if cfg!(target_os = "macos") {
        vec!["-l".to_string()]
    } else {
        Vec::new()
    };
    (program, args)
}

/// Whether `program` is in one of PATH's folders.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
    })
}

/// Ctrl+` (VS Code's toggle), when no widget used the key. By the key's place, left of
/// 1, rather than its character: on many layouts (Spanish, say) it isn't a backtick.
pub(super) fn shortcut() -> Subscription<Message> {
    keyboard::listen().filter_map(|event| match event {
        keyboard::Event::KeyPressed {
            physical_key: Physical::Code(Code::Backquote),
            modifiers,
            ..
        } if modifiers.control() => Some(Message::ToggleTerminal),
        _ => None,
    })
}
