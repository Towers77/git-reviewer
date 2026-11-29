//! The embedded terminal: a shell per worktree, in its folder, drawn below the diff by
//! `iced_term` (alacritty's terminal emulator in an iced widget).
//!
//! A worktree's shell starts the first time its panel is opened (the changes header's
//! button, or Ctrl+`), and keeps running while another worktree is selected or its panel
//! is hidden, so its history and running commands survive. Each worktree remembers
//! whether its panel is shown; hidden, it's down to its bar at the bottom. × ends the
//! shell, as does `exit`; so does removing or archiving the worktree. The panel's height
//! is dragged by the divider over it (see `panels::TerminalHeight`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::keyboard::{
    self,
    key::{Code, Physical},
};
use iced::widget::{column, container, mouse_area, row, rule, space, text};
use iced::{Alignment::Center, Animation, Element, Fill, Padding, Subscription, Task};
use iced_term::actions::Action;
use iced_term::settings::{BackendSettings, FontSettings, Settings};
use iced_term::{BackendCommand, ColorPalette, Terminal, TerminalView};

use super::changes::icon_button;
use super::reveal::reveal_at_height;
use super::terminal_scrollbar;
use super::{App, AppError, Message, panels};
use crate::git::Workspace;
use crate::theme::palette::{Rgb, TerminalColors, ThemeSettings};
use crate::theme::{self, fonts, icons, layouts, motion, text_sizes};

/// How long removing a worktree waits on Windows after ending its shell: a folder that's
/// a running program's current folder can't be deleted there, and the shell takes a
/// moment to exit once its terminal is gone.
pub(super) const SHELL_EXIT_WAIT: Duration = Duration::from_millis(500);

/// A worktree's shell.
pub(super) struct Shell {
    pub(super) terminal: Terminal,
    /// What the panel's bar calls it: the program's name ("pwsh", "zsh").
    name: String,
    /// Whether its panel is shown in full, while its worktree is selected, rather than
    /// just its bar (its `value`), and its opening and closing, like a folding section's.
    shown: Animation<bool>,
}

impl Shell {
    /// Whether its panel is shown in full (or opening), rather than just its bar.
    fn is_shown(&self) -> bool {
        self.shown.value()
    }
}

/// The opening and closing of a terminal panel, starting `shown`: the same motion as a
/// folding section's (see `App::fold`).
fn fold(shown: bool) -> Animation<bool> {
    Animation::new(shown)
        .duration(motion::DURATION)
        .easing(motion::EASING)
}

impl App {
    /// The selected worktree's shell, if it has one.
    fn selected_shell(&self) -> Option<&Shell> {
        self.shells.get(self.selected_worktree_path.as_ref()?)
    }

    /// Whether a terminal panel is opening or closing (`App::subscription` redraws it
    /// every frame meanwhile).
    pub(super) fn is_terminal_folding(&self) -> bool {
        self.selected_shell()
            .is_some_and(|shell| shell.shown.is_animating(self.now))
    }

    /// The header button, the bar's chevron and Ctrl+`: shows the selected worktree's
    /// panel, starting its shell the first time, or hides it down to its bar.
    pub(super) fn toggle_terminal(&mut self) -> Task<Message> {
        let Some(worktree) = self.selected_worktree_path.clone() else {
            return Task::none();
        };
        if let Some(shell) = self.shells.get_mut(&worktree) {
            // From wherever it is: a click mid-fold turns it back from there.
            let shown = !shell.is_shown();
            shell.shown.go_mut(shown, self.now);
            if !shown {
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
        let settings = settings(program, args, &worktree, &self.state.theme);
        match Terminal::new(self.last_terminal_id, settings) {
            Ok(terminal) => {
                let focus = TerminalView::focus(terminal.widget_id().clone());
                // It opens from its bar, like any other time it's shown.
                let shell = Shell {
                    terminal,
                    name,
                    shown: fold(false).go(true, self.now),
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

    /// Gives the terminal with id `terminal` the keyboard focus, after a press on its
    /// panel outside the terminal widget itself (see `Message::FocusTerminal`).
    pub(super) fn focus_terminal(&self, terminal: u64) -> Task<Message> {
        self.shells
            .values()
            .find(|shell| shell.terminal.id == terminal)
            .map_or_else(Task::none, |shell| {
                TerminalView::focus(shell.terminal.widget_id().clone())
            })
    }

    /// The terminal with id `terminal`'s scrollbar was dragged or clicked: scrolls it
    /// `offset` lines back from the bottom.
    pub(super) fn scroll_terminal(&mut self, terminal: u64, offset: usize) {
        let Some(shell) = self
            .shells
            .values_mut()
            .find(|shell| shell.terminal.id == terminal)
        else {
            return;
        };
        // Not in a full-screen program (no history then), where iced_term turns a
        // scroll into arrow keys for the program.
        let scroll = shell.terminal.scroll_state();
        if scroll.history == 0 {
            return;
        }
        let delta = offset.min(scroll.history) as i32 - scroll.offset as i32;
        if delta != 0 {
            let command = iced_term::Command::ProxyToBackend(BackendCommand::Scroll(delta));
            shell.terminal.handle(command);
        }
    }

    /// Colors every shell in the theme just picked (see `App::set_theme`), the hidden
    /// ones too.
    pub(super) fn recolor_shells(&mut self) {
        let palette = color_palette(&self.state.theme);
        for shell in self.shells.values_mut() {
            let recolor = iced_term::Command::ChangeTheme(Box::new(palette.clone()));
            shell.terminal.handle(recolor);
        }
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
            && shell.is_shown()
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

    /// The terminal panel's height as shown now (see `TerminalHeight::fitted`), while the
    /// selected worktree's panel is shown in full, and not opening or closing.
    fn terminal_height(&self) -> Option<f32> {
        self.selected_shell()
            .filter(|shell| shell.is_shown() && !shell.shown.is_animating(self.now))
            .map(|_| self.state.terminal.fitted(self.window_height))
    }

    /// The selected worktree's terminal panel, while it has a shell: a bar (its name,
    /// hide or show, end) over the shell, or just the bar while it's hidden.
    pub(super) fn terminal_panel(&self) -> Option<Element<'_, Message>> {
        let shell = self.selected_shell()?;
        let c = &self.colors;
        // Down while shown, to hide it; up while hidden, to show it again.
        let chevron = if shell.is_shown() {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_UP
        };
        let bar = row![
            theme::label(c, "TERMINAL"),
            text("·").size(text_sizes::LABEL).color(c.text_muted),
            text(&shell.name)
                .size(text_sizes::LABEL)
                .color(c.text_muted),
            space().width(Fill),
            icon_button(c, chevron, Message::ToggleTerminal, false),
            icon_button(c, icons::X, Message::EndTerminal, false),
        ]
        .spacing(6)
        .align_y(Center);

        // The bar in the side panels' darker color, so it stands apart from the shell
        // under it, which has the diff's background.
        let mut panel = column![
            rule::horizontal(1).style(theme::divider(c)),
            container(bar)
                .height(layouts::TERMINAL_BAR_HEIGHT)
                .padding([0.0, layouts::PANEL_PADDING_X])
                .align_y(Center)
                .style(theme::background(c.panel)),
        ];
        // The shell, while it's shown or on its way in or out. It's laid out at its full
        // height throughout and only cut shorter (see `reveal_at_height`): resized every
        // frame instead, the shell would reflow its output all the way.
        if shell.is_shown() || shell.shown.is_animating(self.now) {
            let full = self.state.terminal.fitted(self.window_height)
                - layouts::DIVIDER_WIDTH
                - layouts::TERMINAL_BAR_HEIGHT;
            let open = shell.shown.interpolate(0.0, 1.0, self.now);
            // Padded at the sides, so the text lines up with the bar's title instead of
            // touching the panel's edges; the padding has the shell's background. The
            // scrollbar takes the right side's padding, at the panel's edge.
            let scroll = shell.terminal.scroll_state();
            let id = shell.terminal.id;
            let body = container(row![
                TerminalView::show(&shell.terminal).map(Message::Terminal),
                space().width(layouts::PANEL_PADDING_X - terminal_scrollbar::WIDTH),
                terminal_scrollbar::scrollbar(c, id, scroll),
            ])
            .padding(Padding::ZERO.left(layouts::PANEL_PADDING_X))
            .style(theme::background(c.background));
            // A press in the padding (or on the bar with nothing to scroll) makes the
            // terminal widget drop its focus, as it does for any press outside it; in
            // VS Code that's still the terminal, so it gets it back.
            let view = mouse_area(body).on_press(Message::FocusTerminal(id));
            panel = panel.push(reveal_at_height(view, full, open));
        }
        Some(panel.into())
    }

    /// The grab area of the divider over the terminal, laid over the diff's column (see
    /// `panels::terminal_handle`), while the terminal is shown in full; else nothing.
    pub(super) fn terminal_handle(&self) -> Element<'_, Message> {
        match self.terminal_height() {
            Some(height) => panels::terminal_handle(height),
            None => space().into(),
        }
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

/// How a shell is started: `program` in `folder`, in Fira Code like the diff, in the
/// `theme`'s colors.
fn settings(program: String, args: Vec<String>, folder: &Path, theme: &ThemeSettings) -> Settings {
    Settings {
        font: FontSettings {
            size: layouts::TERMINAL_TEXT_SIZE,
            font_type: fonts::MONO,
            ..FontSettings::default()
        },
        theme: iced_term::settings::ThemeSettings::new(Box::new(color_palette(theme))),
        backend: BackendSettings {
            program,
            args,
            env: HashMap::new(),
            working_directory: Some(folder.to_path_buf()),
        },
    }
}

/// The terminal's colors for `theme` (see `TerminalColors`), as iced_term takes them.
fn color_palette(theme: &ThemeSettings) -> ColorPalette {
    let colors = TerminalColors::new(theme);
    let hex = |rgb: Rgb| rgb.to_string();
    let [black, red, green, yellow, blue, magenta, cyan, white] = colors.normal.map(hex);
    let [
        bright_black,
        bright_red,
        bright_green,
        bright_yellow,
        bright_blue,
        bright_magenta,
        bright_cyan,
        bright_white,
    ] = colors.bright.map(hex);
    let [
        dim_black,
        dim_red,
        dim_green,
        dim_yellow,
        dim_blue,
        dim_magenta,
        dim_cyan,
        dim_white,
    ] = colors.dim.map(hex);

    ColorPalette {
        foreground: hex(colors.foreground),
        background: hex(colors.background),
        black,
        red,
        green,
        yellow,
        blue,
        magenta,
        cyan,
        white,
        bright_black,
        bright_red,
        bright_green,
        bright_yellow,
        bright_blue,
        bright_magenta,
        bright_cyan,
        bright_white,
        // Bold text in the plain text color, as in Catppuccin's themes.
        bright_foreground: None,
        dim_foreground: hex(colors.dim_foreground),
        dim_black,
        dim_red,
        dim_green,
        dim_yellow,
        dim_blue,
        dim_magenta,
        dim_cyan,
        dim_white,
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
