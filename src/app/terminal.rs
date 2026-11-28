//! The embedded terminal: a shell per worktree, in its folder, drawn below the diff by
//! `iced_term` (alacritty's terminal emulator in an iced widget).
//!
//! A worktree's shell starts the first time its panel is opened (the changes header's
//! button, or Ctrl+`), and keeps running while another worktree is selected or its panel
//! is hidden, so its history and running commands survive. Each worktree remembers
//! whether its panel is shown. × ends the shell, as does `exit`; so does removing or
//! archiving the worktree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::keyboard::{
    self,
    key::{Code, Physical},
};
use iced::widget::{column, container, row, rule, space, text};
use iced::{Alignment::Center, Element, Fill, Subscription, Task};
use iced_term::actions::Action;
use iced_term::settings::{BackendSettings, FontSettings, Settings};
use iced_term::{BackendCommand, Terminal, TerminalView};

use super::changes::icon_button;
use super::{App, AppError, Message};
use crate::git::Workspace;
use crate::theme::{self, fonts, icons, layouts, text_sizes};

/// The panel's height until it can be dragged.
pub(super) const TEST_HEIGHT: f32 = 300.0;

/// How long removing a worktree waits on Windows after ending its shell: a folder that's
/// a running program's current folder can't be deleted there, and the shell takes a
/// moment to exit once its terminal is gone.
pub(super) const SHELL_EXIT_WAIT: Duration = Duration::from_millis(500);

/// A worktree's shell.
pub(super) struct Shell {
    pub(super) terminal: Terminal,
    /// What the panel's bar calls it: the program's name ("pwsh", "zsh").
    name: String,
    /// Whether its panel is shown, while its worktree is selected.
    shown: bool,
}

impl App {
    /// The selected worktree's shell, while its panel is shown.
    fn shown_shell(&self) -> Option<&Shell> {
        let worktree = self.selected_worktree_path.as_ref()?;
        self.shells.get(worktree).filter(|shell| shell.shown)
    }

    /// The header button and Ctrl+`: shows the selected worktree's panel, starting its
    /// shell the first time, or hides it if it's shown.
    pub(super) fn toggle_terminal(&mut self) -> Task<Message> {
        let Some(worktree) = self.selected_worktree_path.clone() else {
            return Task::none();
        };
        if let Some(shell) = self.shells.get_mut(&worktree) {
            shell.shown = !shell.shown;
            if !shell.shown {
                return Task::none();
            }
            // Shown again: it may have been drawn at another size meanwhile.
            self.fit_shown_shell();
            let id = shell_widget(&self.shells, &worktree);
            return id.map_or_else(Task::none, TerminalView::focus);
        }

        // A new id for every shell: iced_term's subscription is known by its id alone,
        // so a shell opened right after one ended (before iced next compares
        // subscriptions) would otherwise be handed the ended one's output stream.
        self.last_terminal_id += 1;
        let (program, args) = shell_program();
        let name = Path::new(&program).file_stem().map_or_else(
            || program.clone(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        match Terminal::new(self.last_terminal_id, settings(program, args, &worktree)) {
            Ok(terminal) => {
                let focus = TerminalView::focus(terminal.widget_id().clone());
                let shell = Shell {
                    terminal,
                    name,
                    shown: true,
                };
                self.shells.insert(worktree, shell);
                self.fit_shown_shell();
                focus
            }
            Err(err) => {
                self.show_error(AppError::Message(format!("Couldn't start a shell: {err}")));
                Task::none()
            }
        }
    }

    /// The panel bar's chevron: hides the selected worktree's panel; its shell runs on.
    pub(super) fn hide_terminal(&mut self) {
        if let Some(worktree) = &self.selected_worktree_path
            && let Some(shell) = self.shells.get_mut(worktree)
        {
            shell.shown = false;
        }
    }

    /// Ends `worktree`'s shell, if it has one.
    pub(super) fn end_shell(&mut self, worktree: &Path) -> Task<Message> {
        match self.shells.remove(worktree) {
            Some(shell) => self.end_terminal(shell.terminal),
            None => Task::none(),
        }
    }

    /// Ends the shells of worktrees that aren't in the workspace any more, once another
    /// root is chosen.
    pub(super) fn end_unlisted_shells(&mut self) -> Task<Message> {
        self.end_shells_where(|_| true)
    }

    /// Ends the shells of the archived `repo`'s worktrees, which aren't listed any more.
    pub(super) fn end_archived_shells(&mut self, repo: &Path) -> Task<Message> {
        let worktrees: Vec<PathBuf> = match &self.workspace {
            Ok(workspace) => workspace
                .archived()
                .iter()
                .filter(|archived| archived.path() == repo)
                .flat_map(|archived| archived.worktrees())
                .map(|worktree| worktree.path().to_path_buf())
                .collect(),
            Err(_) => Vec::new(),
        };
        Task::batch(worktrees.iter().map(|worktree| self.end_shell(worktree)))
    }

    /// After a rescan, ends the shells of worktrees that are gone: not listed, and their
    /// folder deleted (removed outside the app). Not listed alone isn't enough: a scan
    /// leaves out a repo git failed to open, and that may pass, while ending a shell
    /// loses what runs in it.
    pub(super) fn end_deleted_shells(&mut self) -> Task<Message> {
        self.end_shells_where(|worktree| !worktree.is_dir())
    }

    /// Ends the shells of the worktrees that aren't in the workspace and `gone` picks.
    fn end_shells_where(&mut self, gone: impl Fn(&Path) -> bool) -> Task<Message> {
        let ended: Vec<PathBuf> = self
            .shells
            .keys()
            .filter(|worktree| !in_workspace(&self.workspace, worktree) && gone(worktree))
            .cloned()
            .collect();
        Task::batch(ended.iter().map(|worktree| self.end_shell(worktree)))
    }

    /// Something from a terminal: a key typed, a resize, output from its shell.
    pub(super) fn terminal_event(&mut self, event: iced_term::Event) -> Task<Message> {
        let iced_term::Event::BackendCall(id, command) = event;
        // The panel's size, as the shown terminal reports it: what another shell is
        // given when it's shown in its place (see `fit_shown_shell`).
        if let BackendCommand::Resize(Some(size), _) = &command {
            self.terminal_size = Some(*size);
        }
        let Some((worktree, shell)) = self
            .shells
            .iter_mut()
            .find(|(_, shell)| shell.terminal.id == id)
        else {
            return Task::none();
        };
        let action = shell
            .terminal
            .handle(iced_term::Command::ProxyToBackend(command));
        // The shell exited (`exit`): its panel goes too.
        if action == Action::Shutdown {
            let worktree = worktree.clone();
            return self.end_shell(&worktree);
        }
        Task::none()
    }

    /// Sizes the shown shell to the panel. The terminal widget tells its shell its size
    /// only when its own size changes, and the widget is the same one whichever shell it
    /// draws: one shown in the place of another would keep the size it was last drawn at.
    pub(super) fn fit_shown_shell(&mut self) {
        let Some(size) = self.terminal_size else {
            return;
        };
        if let Some(worktree) = &self.selected_worktree_path
            && let Some(shell) = self.shells.get_mut(worktree)
            && shell.shown
        {
            let resize = BackendCommand::Resize(Some(size), None);
            shell
                .terminal
                .handle(iced_term::Command::ProxyToBackend(resize));
        }
    }

    /// Ends a shell taken out of `shells`, in two steps. Its output stream (its
    /// `subscription`) must stop first: dropped while that stream runs, it would spin
    /// forever on the closed channel (iced_term's stream loops on `None` once the shell
    /// has exited). iced stops a subscription right after the `update` that left it
    /// out, and a `Task::done` message is only handled after that (checked in
    /// iced_winit's `update`). So the terminal is dropped by `Message::TerminalEnded`,
    /// with its id: other messages may be handled before that one, ending other shells,
    /// whose streams are still running.
    pub(super) fn end_terminal(&mut self, terminal: Terminal) -> Task<Message> {
        let id = terminal.id;
        self.ended_terminals.push(terminal);
        Task::done(Message::TerminalEnded(id))
    }

    /// Every running shell's output, the hidden ones' too: a shell whose output isn't
    /// read stalls once its buffer is full.
    pub(super) fn terminal_subscriptions(&self) -> Subscription<Message> {
        Subscription::batch(
            self.shells
                .values()
                .map(|shell| shell.terminal.subscription().map(Message::Terminal)),
        )
    }

    /// The selected worktree's terminal panel, while it's shown: a bar (its name, hide,
    /// end) over the shell.
    pub(super) fn terminal_panel(&self) -> Option<Element<'_, Message>> {
        let shell = self.shown_shell()?;
        let c = &self.colors;
        let bar = row![
            theme::label(c, "TERMINAL"),
            text("·").size(text_sizes::LABEL).color(c.text_muted),
            text(&shell.name)
                .size(text_sizes::LABEL)
                .color(c.text_muted),
            space().width(Fill),
            icon_button(c, icons::CHEVRON_DOWN, Message::HideTerminal, false),
            icon_button(c, icons::X, Message::EndTerminal, false),
        ]
        .spacing(6)
        .align_y(Center);

        Some(
            column![
                rule::horizontal(1).style(theme::divider(c)),
                container(bar)
                    .height(layouts::TERMINAL_BAR_HEIGHT)
                    .padding([0.0, layouts::PANEL_PADDING_X])
                    .align_y(Center),
                container(TerminalView::show(&shell.terminal).map(Message::Terminal))
                    .height(TEST_HEIGHT),
            ]
            .into(),
        )
    }
}

/// The id of `worktree`'s terminal widget, to focus it.
fn shell_widget(shells: &HashMap<PathBuf, Shell>, worktree: &Path) -> Option<iced::widget::Id> {
    shells
        .get(worktree)
        .map(|shell| shell.terminal.widget_id().clone())
}

/// Whether `worktree` is one of the workspace's (non-archived) worktrees.
fn in_workspace<E>(workspace: &Result<Workspace, E>, worktree: &Path) -> bool {
    workspace.as_ref().is_ok_and(|workspace| {
        workspace
            .repos()
            .iter()
            .flat_map(|repo| repo.worktrees())
            .any(|candidate| candidate.path() == worktree)
    })
}

/// How a shell is started: `program` in `folder`, in Fira Code like the diff.
fn settings(program: String, args: Vec<String>, folder: &Path) -> Settings {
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
fn shell_program() -> (String, Vec<String>) {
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
