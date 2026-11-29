//! The application: state, messages, `update`, and `view`, which puts the top bar over
//! the three panels. Each panel lives in its own file as an `impl App` block; being child
//! modules, they can read `App`'s private fields directly.

mod changes;
mod diff;
mod file_icon;
mod panels;
mod popup;
mod reveal;
mod select_area;
mod sidebar;
mod slide;
mod sticky;
mod terminal;
mod terminal_scrollbar;
mod theme_menu;
mod toast;
mod watch;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::env::args;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf, absolute};
use std::sync::{Arc, LazyLock, mpsc};
use std::thread;

use iced::futures::channel::oneshot;
use iced::widget::{
    Container, button, column, container, row, rule, space, stack, text, text_editor,
};
use iced::{Alignment::Center, Animation, Color, Element, Fill, Subscription, Task, Theme, window};
use rfd::{MessageButtons, MessageDialogResult, MessageLevel};
use std::time::{Duration, Instant};

use crate::config::{Config, ConfigError};
use crate::git::{ChangeKind, Diff, DiffSource, GitError, Repo, Status, Workspace, Worktree};
use crate::highlight::{Flavor, LineColors};
use crate::state::State;
use crate::theme::icons::{self, icon};
use crate::theme::palette::Accent;
use crate::theme::{self, Colors, fonts, icon_sizes, layouts, motion, text_sizes};
use diff::{ChangeStep, DiffView};
use panels::Divider;
pub use panels::{PanelWidths, TerminalHeight, min_window_width};
use theme_menu::{ThemeDrafts, ThemeEdit};
use toast::{Confirmation, Kind as ToastKind, Toasts, Topic};

#[derive(Debug, Clone)]
pub enum Message {
    WorktreeSelected(PathBuf),
    FileSelected {
        path: String,
        source: DiffSource,
    },
    /// The diff was scrolled; how far down it is now, in pixels.
    DiffScrolled(f32),
    /// The diff's scrolling area was drawn at a new height, in pixels.
    DiffResized(f32),
    /// The mouse went down on the diff's code, moved with the button down, or let go:
    /// selecting it (see `select_area`).
    DiffPressed(select_area::Press),
    DiffDragged(select_area::Drag),
    DiffReleased,
    /// Ctrl+C (⌘+C), Ctrl+A (⌘+A) or Escape, unused by any widget (see
    /// `diff::selection_shortcuts`).
    CopyDiffSelection,
    SelectAllOfDiff,
    ClearDiffSelection,
    /// A previous / next change arrow in the diff's header was clicked, or its shortcut
    /// pressed (see `diff::change_shortcuts`).
    JumpToChange(ChangeStep),
    /// The syntax colors of a diff's lines are worked out (see
    /// `DiffView::start_highlighting`); `None` if it's not a language we highlight.
    DiffHighlighted(Arc<Diff>, Option<Vec<LineColors>>),
    /// A rescan is done (see `App::rescan`); `None` if its thread panicked.
    Rescanned(Option<Scanned>),
    /// The selected worktree's status is read (see `App::load_status`): the request's
    /// number, and what was read (`None` if its thread panicked).
    StatusLoaded(u64, Option<LoadedStatus>),
    /// A file's diff is read (see `App::load_diff`): the request's number, which file
    /// and side, and the diff (`None` if its thread panicked).
    DiffLoaded(u64, (String, DiffSource), Option<Result<Diff, GitError>>),
    /// A git action that changes the selected worktree (stage, discard...) is done.
    ActionDone(Result<(), GitError>),
    /// A commit is done: the message it was made with, and how it went.
    Committed(String, Result<(), GitError>),
    /// A worktree removal is done: which worktree, and how it went.
    Removed(PathBuf, Result<(), GitError>),
    Refresh,
    /// Something changed on disk in a worktree (from the file watcher).
    FilesChanged,
    WatchFailed(String),
    /// Open the system folder picker to choose the root.
    ChooseRoot,
    /// The picker closed: the chosen folder, or `None` if it was cancelled.
    RootChosen(Option<PathBuf>),
    /// A frame passed while something moves on its own (a spinner, a fold, a toast);
    /// only redraws it.
    Tick,
    /// A discard button was clicked: ask for confirmation first.
    DiscardRequested(DiscardScope),
    /// The confirmation dialog closed; `true` if the user said yes.
    DiscardAnswered(DiscardPlan, bool),
    Stage(String),
    /// A merge change's +, or its group's: mark these conflicted files resolved.
    ResolveRequested(Vec<String>),
    /// Which of them still have conflicts in them (see `Worktree::files_with_conflicts`).
    ResolveChecked(ResolvePlan, Result<Vec<String>, GitError>),
    /// The "still has conflicts" dialog closed; `true` if the user said yes.
    ResolveAnswered(ResolvePlan, bool),
    /// The changes header's Abort button: ask, then abort the merge in progress.
    AbortMergeRequested,
    /// The Abort dialog closed, for that worktree's merge; `true` if the user said yes.
    AbortMergeAnswered(PathBuf, bool),
    Unstage(String),
    StageAll,
    UnstageAll,
    CommitMessageEdited(text_editor::Action),
    Commit,
    FetchAll,
    /// Fetch all is done: how many repos it fetched, and how it went.
    Fetched(usize, Result<(), GitError>),
    Sync,
    /// A Sync or Publish is done: what its confirmation says (see
    /// `App::remote_confirmation`), and how it went.
    Synced(Confirmation, Result<(), GitError>),
    Publish,
    Published(Confirmation, Result<(), GitError>),
    /// A footer button (remove worktree / delete branch) was clicked.
    RemovalRequested(Removal),
    /// The confirmation for a worktree with uncommitted changes closed; `true` if yes.
    RemovalAnswered(RemovalPlan, bool),
    /// A section header was clicked: fold the section away, or open it again.
    ToggleSection(Section),
    /// "Archive repository" was clicked in a repo's menu, with the repo's folder.
    ArchiveRepo(PathBuf),
    /// A repo's ⋯ button was clicked, with the repo's folder: open its menu, or close it.
    RepoMenuToggled(PathBuf),
    /// The top bar's theme button was clicked: open the theme menu, or close it.
    ThemeMenuToggled,
    /// The open menu was closed by a click outside it or Escape (see `popup`).
    MenuDismissed,
    /// A change in the theme menu.
    Theme(ThemeEdit),
    /// A color was picked in a repo's menu, for its badge.
    RepoColorPicked(PathBuf, Accent),
    /// An archived repo's unarchive button was clicked, with the repo's folder.
    UnarchiveRepo(PathBuf),
    /// The sidebar's Archived header was clicked: open or close the list.
    ToggleArchived,
    /// The cursor entered (`hovered`) or left a repo's header in the sidebar.
    RepoHovered {
        repo: PathBuf,
        hovered: bool,
    },
    /// A toast's close button was clicked, with the toast's id.
    DismissToast(u64),
    /// The mouse went onto (`true`) or off a toast, with the toast's id.
    ToastHovered(u64, bool),
    /// A click, drag or key in a toast's message, with the toast's id: it selects
    /// text, and edits are dropped (see `toast::Toasts::act`).
    ToastMessageAction(u64, text_editor::Action),
    /// The window gained (`true`) or lost focus.
    WindowFocused(bool),
    /// The mouse went down on a divider between panels.
    DividerGrabbed(Divider),
    /// Where the cursor is while a divider is dragged.
    DividerDragged(iced::Point),
    DividerReleased,
    /// The window's new size.
    WindowResized(iced::Size),
    /// The changes header's terminal button, the terminal bar's chevron, or Ctrl+`: show
    /// the selected worktree's terminal panel (starting its shell the first time), or
    /// hide it down to its bar; the shell runs on.
    ToggleTerminal,
    /// The terminal panel's ×: end the selected worktree's shell.
    EndTerminal,
    /// From the terminal widget: a key typed, a resize, the shell's output.
    Terminal(iced_term::Event),
    /// A terminal's scrollbar was dragged or clicked: scroll the terminal with that id
    /// that many lines back from the bottom.
    TerminalScrolled(u64, usize),
    /// A press on a terminal's panel outside the terminal widget (its padding, its
    /// scrollbar): give the terminal with that id back the keyboard focus it dropped.
    FocusTerminal(u64),
    /// An ended shell's output stream has stopped: its terminal, by id, can be dropped
    /// now, which ends the shell if it's still running (see `App::end_terminal`).
    TerminalEnded(u64),
}

/// A dropdown menu (see `popup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenMenu {
    /// A repo's ⋯ menu in the sidebar, by the repo's folder.
    Repo(PathBuf),
    /// The top bar's theme menu.
    Theme,
}

/// A list section that folds away when its header is clicked, like VS Code's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Section {
    /// The conflicted files group ("MERGE CHANGES").
    Merge,
    /// The staged files group.
    Staged,
    /// The unstaged files group ("CHANGES").
    Changes,
    /// A repo's worktree list in the sidebar, by the repo's name (its folder's name,
    /// unique under the root).
    Repo(String),
}

/// Which footer button was clicked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Removal {
    Worktree,
    /// Remove the worktree, then delete its branch.
    Branch,
}

/// What a removal will act on, fixed when the button is clicked, like `DiscardPlan`:
/// the dialog doesn't block the app, so another worktree may be selected by "Yes" time.
#[derive(Debug, Clone)]
pub struct RemovalPlan {
    removal: Removal,
    worktree: PathBuf,
    /// The branch checked out there; `None` when detached.
    branch: Option<String>,
    /// What the dialog calls the worktree: its branch, or its short commit if detached.
    name: String,
    /// Uncommitted changes when clicked. Any at all means asking first, then forcing git.
    changes: usize,
}

/// Which discard button was clicked.
#[derive(Debug, Clone)]
pub enum DiscardScope {
    File {
        path: String,
        untracked: bool,
    },
    /// Every unstaged change in the worktree, untracked files included.
    All,
}

/// Exactly what a confirmed discard will do, fixed when the button is clicked. The
/// dialog doesn't block the app, so nothing is re-read at "Yes" time: switching
/// worktrees or a file appearing meanwhile can't change what gets thrown away.
#[derive(Debug, Clone)]
pub struct DiscardPlan {
    worktree: PathBuf,
    /// `(path, is_untracked)`, as listed when the button was clicked.
    files: Vec<(String, bool)>,
}

/// Which conflicted files a + marks resolved, and in which worktree, fixed when it's
/// clicked, like `DiscardPlan`: checking them and the dialog both take a while.
#[derive(Debug, Clone)]
pub struct ResolvePlan {
    worktree: PathBuf,
    paths: Vec<String>,
}

/// A workspace scanned on its own thread (see `App::rescan`), and the
/// `App::workspace_version` it was started at. The workspace is in an `Arc` only
/// because a `Message` must be `Clone`; it never actually gets cloned, so
/// `Arc::unwrap_or_clone` takes it out for free.
#[derive(Clone)]
pub struct Scanned {
    version: u64,
    workspace: Arc<Result<Workspace, AppError>>,
}

/// By hand, since the git types have no `Debug` (a `Message` needs one).
impl fmt::Debug for Scanned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Scanned(version {})", self.version)
    }
}

/// A worktree's status and how far it is from its base, read on a thread of its own
/// (see `App::load_status`).
#[derive(Debug, Clone)]
pub struct LoadedStatus {
    status: Result<Status, GitError>,
    /// `None` with no base to compare with.
    base: Option<BaseCounts>,
    /// Whether that base came from the config: one that doesn't resolve is then a typo
    /// worth reporting.
    base_is_configured: bool,
}

/// The base a worktree is compared with (the config's, else origin/HEAD), and its
/// ahead/behind counts against it.
type BaseCounts = (String, Result<(usize, usize), GitError>);

/// Where the background rescan is at (see `App::rescan`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rescan {
    Idle,
    Running,
    /// Running, and another one is due once it's done.
    Queued,
}

/// A push/pull running in the background, which the primary button shows as busy.
#[derive(Debug, Clone, Copy, PartialEq)]
enum RemoteOp {
    Sync,
    Publish,
}

pub struct App {
    workspace: Result<Workspace, AppError>,
    rescan: Rescan,
    /// Goes up with every scan done right away (`scan_now`), so a background one
    /// started before it is dropped: it read the repos before whatever that was for
    /// (a worktree removed, another root).
    workspace_version: u64,
    /// The Sync or Publish in flight and when it started (the spinner's angle comes
    /// from the elapsed time). `None` when idle.
    remote_op: Option<(RemoteOp, Instant)>,
    /// A confirmation (discard or removal) is on screen; clicks that would open another
    /// are ignored.
    dialog_open: bool,
    selected_worktree_path: Option<PathBuf>,
    selected_file: Option<(String, DiffSource)>,
    /// `None` while there's no worktree selected, and while its status is being read.
    status: Option<Result<Status, GitError>>,
    /// The number of the newest status and diff reads asked for (see `load_status` and
    /// `load_diff`): an older one may come back later, and is then dropped.
    status_request: u64,
    diff_request: u64,
    /// When the newest diff read was asked for: the loading spinner's clock.
    diff_requested_at: Instant,
    /// A commit is running (see `Message::Commit`).
    committing: bool,
    /// `None` until a root is given on the command line or saved in the config.
    root: Option<PathBuf>,
    config: Config,
    /// False when the config file exists but couldn't be read: it's then never written,
    /// so whatever the user put in it isn't destroyed.
    config_is_writable: bool,
    /// The selected file's diff, already laid out for drawing (see `diff::DiffView`).
    diff: Option<Result<DiffView, GitError>>,
    /// How far down the diff is scrolled, in pixels: only the lines around it are built
    /// (see `diff::chunk_layers`).
    diff_scroll_y: f32,
    /// How tall the diff's scrolling area is, as last drawn (0 until it's first drawn):
    /// with the diff's own height, it tells how far down it scrolls, for the header's
    /// change arrows. It's the panel's, not the file's, so a new file keeps it.
    diff_viewport_height: f32,
    /// While a selection is dragged, how far the mouse is above (negative) or below the
    /// diff's visible area, 0 inside it: past an edge, the diff scrolls that way on each
    /// frame (see `App::autoscroll_diff`), from `autoscrolled_at` on.
    diff_overshoot: f32,
    autoscrolled_at: Instant,
    /// The error toasts, shown or still leaving (see `toast`).
    toasts: Toasts,
    commit_message: text_editor::Content,
    /// The merge whose message was put in the commit box (its `MERGE_HEAD`), and the
    /// box's text then: it's put there once per merge, so emptying the box sticks, and
    /// taken out when the merge is over, unless it was edited (see `prefill_merge`).
    merge_prefill: Option<(String, String)>,
    base_counts: Option<(String, (usize, usize))>,
    /// Set when the selected repo's base from the config doesn't resolve: Del. branch
    /// is then off. It's told in the toast; `reported_base_error` is the last one told,
    /// kept across worktree switches so the same one isn't told again and again.
    base_error: Option<String>,
    reported_base_error: Option<String>,
    /// Sections folded away by the user; every other section is open. Kept while the
    /// app runs, across worktree switches, like VS Code (not saved to the config).
    collapsed: HashSet<Section>,
    /// The folding of every section opened or closed since the app started (see
    /// `fold`). A section that was never clicked has none: it's simply open or closed.
    folds: HashMap<Section, Animation<bool>>,
    /// When the message being handled came in: what animations are drawn at. Set by
    /// `update`, so `view` draws every animation at the same moment.
    now: Instant,
    /// The repo whose sidebar header is under the cursor, by folder: it shows its archive
    /// button in place of its worktree count.
    hovered_repo: Option<PathBuf>,
    /// The dropdown that's open, if any: one at a time.
    menu: Option<OpenMenu>,
    /// What the theme menu's hex fields show: what's typed, which may not be a color
    /// yet. Set from the theme whenever the menu opens or a pick changes it.
    theme_drafts: ThemeDrafts,
    /// What's remembered between runs in `state.toml`: the panel sizes the user dragged
    /// to (what's shown may be smaller: see `PanelWidths::fitted` and
    /// `TerminalHeight::fitted`).
    state: State,
    /// The divider being dragged, if any, and the panel widths when the drag started
    /// (every move is worked out from them: see `PanelWidths::dragged`).
    dragging: Option<(Divider, PanelWidths)>,
    /// Infinite until the window first reports its size, which it does when it opens.
    window_width: f32,
    window_height: f32,
    /// Every color the UI draws with, worked out from `state.theme`, and iced's theme
    /// made from them. Both are rebuilt only when the theme changes.
    colors: Colors,
    iced_theme: Theme,
    /// The running shells, by worktree folder (see `terminal`).
    shells: HashMap<PathBuf, terminal::Shell>,
    /// The terminal panel's size, as last drawn (see `App::fit_shown_shell`); `None`
    /// until a shell is first shown.
    terminal_size: Option<iced::Size>,
    /// Ended shells whose output streams may still run, each dropped by its
    /// `Message::TerminalEnded` (see `App::end_terminal`).
    ended_terminals: Vec<iced_term::Terminal>,
    /// Worktree removals waiting for the worktree's shell to be dropped (see `remove`),
    /// by the shell's terminal id, with their `force`.
    removals_after_shells: HashMap<u64, (RemovalPlan, bool)>,
    /// The id the last shell started was given (see `toggle_terminal`).
    last_terminal_id: u64,
}
impl App {
    /// The root comes from the command line when one is given (and is then remembered
    /// in the config), otherwise from the config.
    pub fn new() -> Self {
        let mut errors = Vec::new();
        // Only an existing folder is used (and remembered): a typo on the command line
        // must not replace a good saved root.
        let cli_root = args()
            .nth(1)
            .map(PathBuf::from)
            .and_then(|path| match absolute(&path) {
                Ok(path) if path.is_dir() => Some(path),
                _ => {
                    errors.push(AppError::Message(format!(
                        "`{}` is not a folder; ignoring it",
                        path.display()
                    )));
                    None
                }
            });

        let loaded = Config::load();
        let config_is_writable = loaded.is_ok();
        let config = match loaded {
            Ok(mut config) => {
                if cli_root.is_some() && config.root != cli_root {
                    config.root = cli_root.clone();
                    if let Err(err) = config.save() {
                        errors.push(config_error(err));
                    }
                }
                config
            }
            // An unreadable or invalid file is reported and left untouched (saving
            // over it would destroy whatever the user wrote); the app runs on defaults.
            Err(err) => {
                errors.push(config_error(err));
                Config::default()
            }
        };

        let (state, bad_theme) = State::load();
        if let Some(warning) = &bad_theme {
            errors.push(AppError::Message(warning.clone()));
        }
        let colors = Colors::new(&state.theme);

        let mut app = App {
            workspace: Err(AppError::Message(String::new())), // replaced by the scan below
            rescan: Rescan::Idle,
            workspace_version: 0,
            remote_op: None,
            dialog_open: false,
            selected_worktree_path: None,
            selected_file: None,
            status: None,
            status_request: 0,
            diff_request: 0,
            diff_requested_at: Instant::now(),
            committing: false,
            root: cli_root.or_else(|| config.root.clone()),
            config,
            config_is_writable,
            diff: None,
            diff_scroll_y: 0.0,
            diff_viewport_height: 0.0,
            diff_overshoot: 0.0,
            autoscrolled_at: Instant::now(),
            toasts: Toasts::default(),
            commit_message: text_editor::Content::new(),
            merge_prefill: None,
            base_counts: None,
            base_error: None,
            reported_base_error: None,
            collapsed: HashSet::new(),
            folds: HashMap::new(),
            now: Instant::now(),
            hovered_repo: None,
            menu: None,
            theme_drafts: ThemeDrafts::default(),
            state,
            dragging: None,
            window_width: f32::INFINITY,
            window_height: f32::INFINITY,
            iced_theme: theme::app_theme(&colors),
            colors,
            shells: HashMap::new(),
            terminal_size: None,
            ended_terminals: Vec::new(),
            removals_after_shells: HashMap::new(),
            last_terminal_id: 0,
        };
        for error in errors {
            app.show_error(error);
        }
        // Written now, so the file matches what the toast says.
        if bad_theme.is_some() {
            app.save_state("the default theme");
        }
        app.scan_now();
        app
    }

    /// Pins down what a click on a discard button would throw away: the selected
    /// worktree and the exact unstaged files listed right now. `None` when there's
    /// nothing to discard (e.g. a stale click after the list changed).
    fn discard_plan(&self, scope: DiscardScope) -> Option<DiscardPlan> {
        let worktree = self.selected_worktree_path.clone()?;
        let files = match scope {
            DiscardScope::File { path, untracked } => vec![(path, untracked)],
            DiscardScope::All => {
                let Some(Ok(status)) = &self.status else {
                    return None;
                };
                status
                    .files
                    .iter()
                    .filter_map(|file| {
                        let kind = file.unstaged?;
                        Some((file.path.clone(), kind == ChangeKind::Untracked))
                    })
                    .collect()
            }
        };

        (!files.is_empty()).then_some(DiscardPlan { worktree, files })
    }

    /// Pins down what a click on a footer button would remove: the selected worktree,
    /// its branch, and how many uncommitted changes it has right now.
    fn removal_plan(&self, removal: Removal) -> Option<RemovalPlan> {
        let worktree = self.selected_worktree()?;
        let Some(Ok(status)) = &self.status else {
            return None;
        };
        let branch = worktree.branch().map(String::from);
        if removal == Removal::Branch && branch.is_none() {
            return None;
        }

        Some(RemovalPlan {
            removal,
            worktree: worktree.path().to_path_buf(),
            name: branch
                .clone()
                .unwrap_or_else(|| worktree.head()[..7].to_string()),
            branch,
            changes: status.files.len(),
        })
    }

    /// Marks a plan's files resolved (stages them) in the worktree it was made for,
    /// found by path, in order on the git thread. `Message::ActionDone` follows.
    fn resolve(&self, plan: ResolvePlan) -> Task<Message> {
        let worktree = match &self.workspace {
            Ok(workspace) => workspace.find_worktree(&plan.worktree).cloned(),
            Err(_) => None,
        };
        let Some(worktree) = worktree else {
            return Task::none();
        };
        in_order(move || worktree.stage_paths(&plan.paths))
            .map(|result| Message::ActionDone(or_crashed(result)))
    }

    /// Carries out a removal on the worktree it was planned for (found by path, not
    /// whichever is selected now), in order on the git thread (see `in_order`): deleting
    /// a big worktree's files takes a while. `force` lets git throw away the worktree's
    /// uncommitted changes; the branch is still deleted with `-d`, which refuses to lose
    /// commits. `Message::Removed` follows.
    ///
    /// The worktree's shell, if it has one, is ended first, and the removal waits until
    /// it's dropped (`Message::TerminalEnded`, see `App::end_terminal`).
    fn remove(&mut self, plan: RemovalPlan, force: bool) -> Task<Message> {
        match self.shells.remove(&plan.worktree) {
            Some(shell) => {
                self.removals_after_shells
                    .insert(shell.terminal.id, (plan, force));
                self.end_terminal(shell.terminal)
            }
            None => self.start_removal(plan, force, false),
        }
    }

    /// The removal itself (see `remove`). `shell_ended` says the worktree's shell was
    /// just ended.
    fn start_removal(&self, plan: RemovalPlan, force: bool, shell_ended: bool) -> Task<Message> {
        let repo = match &self.workspace {
            Ok(workspace) => workspace.find_repo(&plan.worktree).cloned(),
            Err(_) => None,
        };
        let Some(repo) = repo else {
            return Task::none();
        };

        // On Windows, a program's current folder can't be deleted, and a shell takes a
        // moment to exit once its terminal is dropped (see `terminal::SHELL_EXIT_WAIT`).
        let wait_for_shell = cfg!(windows) && shell_ended;
        let worktree = plan.worktree.clone();
        in_order(move || {
            if wait_for_shell {
                thread::sleep(terminal::SHELL_EXIT_WAIT);
            }
            repo.remove_worktree(&plan.worktree, force).and_then(|()| {
                match (plan.removal, &plan.branch) {
                    (Removal::Branch, Some(branch)) => repo.delete_branch(branch),
                    _ => Ok(()),
                }
            })
        })
        .map(move |result| Message::Removed(worktree.clone(), or_crashed(result)))
    }

    /// Switches to another root folder: remembers it in the config, forgets the old
    /// selection, and rescans. The watcher follows on its own, since the worktree list
    /// it's keyed on changes.
    fn set_root(&mut self, root: PathBuf) -> Task<Message> {
        self.root = Some(root.clone());
        if self.config_is_writable {
            self.config.root = Some(root);
            if let Err(err) = self.config.save() {
                self.show_error(config_error(err));
            }
        }

        self.scan_now();
        // The old root's worktrees, shells and all, are gone from the app.
        let ended = self.end_unlisted_shells();
        Task::batch([ended, self.select_worktree(None)])
    }

    /// Selects a worktree, or none, and forgets what was shown of the previous one. Its
    /// status is read next: the `Task` that does it.
    fn select_worktree(&mut self, path: Option<PathBuf>) -> Task<Message> {
        self.selected_worktree_path = path;
        self.selected_file = None;
        self.diff = None;
        // Not the previous worktree's while this one's loads: its files could be
        // clicked, in the wrong worktree.
        self.status = None;
        self.base_counts = None;
        self.base_error = None;
        // Its shell, if its panel is shown, takes the place of the previous one's.
        self.fit_shown_shell();
        self.load_status()
    }

    /// Scans the workspace right away, on the UI thread: for the moments that can't
    /// show the old one any longer (startup, another root). Everything else uses
    /// `rescan`.
    fn scan_now(&mut self) {
        self.workspace = scan_root(self.root.as_deref(), &self.state.sidebar.archived);
        self.workspace_version += 1;
        if matches!(self.menu, Some(OpenMenu::Repo(_))) {
            self.menu = None;
        }
    }

    /// Drops the result of a rescan that's running, and queues a fresh one: for changes
    /// that scan would undo, as it read the repos (or the archived list) before them.
    fn invalidate_scans(&mut self) {
        self.workspace_version += 1;
        if self.rescan == Rescan::Running {
            self.rescan = Rescan::Queued;
        }
    }

    /// Scans the workspace again, on a thread of its own (see `on_thread`): that's a
    /// few git calls per worktree (half a second for 25 worktrees, measured), and the
    /// app must keep responding meanwhile. The result comes back as
    /// `Message::Rescanned`.
    ///
    /// One at a time: a rescan asked for while one runs is queued, once however often
    /// it's asked for (file changes come in bursts), and starts when that one is done.
    /// The running one may have read the repos before whatever changed.
    fn rescan(&mut self) -> Task<Message> {
        match self.rescan {
            Rescan::Idle => {
                self.rescan = Rescan::Running;
                let (root, version) = (self.root.clone(), self.workspace_version);
                let archived = self.state.sidebar.archived.clone();
                on_thread(move || {
                    let workspace = Arc::new(scan_root(root.as_deref(), &archived));
                    Scanned { version, workspace }
                })
                .map(Message::Rescanned)
            }
            Rescan::Running | Rescan::Queued => {
                self.rescan = Rescan::Queued;
                Task::none()
            }
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        self.now = Instant::now();
        self.toasts.expire(self.now);
        self.toasts.prune(self.now);
        let task = self.handle(message);

        // Many messages can load a diff (opening a file, staging, a refresh...), so a
        // new one's highlighting is started here, after any of them.
        let flavor = Flavor::for_background(self.colors.light);
        match &mut self.diff {
            Some(Ok(diff)) => match diff.start_highlighting(flavor) {
                Some(highlighting) => Task::batch([task, highlighting]),
                None => task,
            },
            _ => task,
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WorktreeSelected(path) => return self.select_worktree(Some(path)),
            Message::Refresh | Message::FilesChanged => {
                // The Refresh button also re-reads the config's bases, so fixing one
                // doesn't need a restart. (The root stays: it decides what's watched.)
                if matches!(message, Message::Refresh) {
                    match Config::load() {
                        Ok(config) => self.config.bases = config.bases,
                        Err(err) => self.show_error(config_error(err)),
                    }
                    self.reported_base_error = None;
                }
                return self.rescan();
            }
            Message::Rescanned(scan) => {
                let queued = self.rescan == Rescan::Queued;
                self.rescan = Rescan::Idle;
                let mut tasks = Vec::new();
                match scan {
                    // Dropped if the workspace was scanned right away meanwhile (see
                    // `workspace_version`).
                    Some(Scanned { version, workspace }) if version == self.workspace_version => {
                        self.workspace = Arc::unwrap_or_clone(workspace);
                        // A repo's menu stays open only while the repo is still there;
                        // else it would open by itself if the repo came back.
                        if let Some(OpenMenu::Repo(open)) = &self.menu {
                            let kept = self.workspace.as_ref().is_ok_and(|workspace| {
                                workspace.repos().iter().any(|repo| repo.path() == open)
                            });
                            if !kept {
                                self.menu = None;
                            }
                        }
                        // Worktrees removed outside the app take their shells along.
                        tasks.push(self.end_deleted_shells());
                        // The selected worktree may be gone (removed outside the app).
                        let task = if self.selected_worktree().is_none() {
                            self.select_worktree(None)
                        } else {
                            self.load_status()
                        };
                        tasks.push(task);
                    }
                    Some(_) => {}
                    None => {
                        self.show_error(AppError::Message(
                            "Refreshing stopped unexpectedly (an internal error)".to_string(),
                        ));
                    }
                }
                if queued {
                    tasks.push(self.rescan());
                }
                return Task::batch(tasks);
            }
            Message::StatusLoaded(request, loaded) => {
                // Only the newest read asked for: an older one read the repo before
                // whatever the newer one was asked for.
                if request != self.status_request {
                    return Task::none();
                }
                match loaded {
                    Some(loaded) => self.apply_status(loaded),
                    None => self.status = Some(Err(thread_crashed())),
                }
                return self.retarget_selected_file();
            }
            Message::DiffLoaded(request, file, diff) => {
                // Only the newest read asked for, and only while that file and side are
                // still the selected ones.
                if request == self.diff_request && self.selected_file.as_ref() == Some(&file) {
                    self.show_diff(&file.0, file.1, or_crashed(diff));
                }
            }
            Message::ActionDone(result) => {
                self.report(result);
                return self.load_status();
            }
            Message::Committed(message, result) => {
                self.committing = false;
                // Cleared, unless it was edited while the commit ran.
                if result.is_ok() && self.commit_message.text() == message {
                    self.commit_message = text_editor::Content::new();
                }
                self.report(result);
                return self.load_status();
            }
            Message::Removed(worktree, result) => {
                let removed = result.is_ok();
                self.report(result);
                // A scan that started before this still lists the removed worktree.
                self.invalidate_scans();
                let mut tasks = vec![self.rescan()];
                if removed && self.selected_worktree_path.as_ref() == Some(&worktree) {
                    tasks.push(self.select_worktree(None));
                } else {
                    tasks.push(self.load_status());
                }
                return Task::batch(tasks);
            }
            Message::WatchFailed(reason) => {
                self.show_error(AppError::Message(format!(
                    "Auto-refresh unavailable ({reason}); use Refresh"
                )));
            }
            Message::ChooseRoot => {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Choose the folder that holds your repos");
                if let Some(root) = &self.root {
                    dialog = dialog.set_directory(root);
                }
                // The dialog is the OS's own; awaiting it as a task keeps the app's
                // event loop running while it's open.
                return Task::perform(dialog.pick_folder(), |folder| {
                    Message::RootChosen(folder.map(|handle| handle.path().to_path_buf()))
                });
            }
            Message::RootChosen(Some(root)) => return self.set_root(root),
            Message::RootChosen(None) => {} // picker cancelled
            Message::FileSelected { path, source } => {
                // The file already shown: nothing to do (as in VS Code).
                if matches!(&self.diff, Some(Ok(view)) if view.is_of(&path, source)) {
                    return Task::none();
                }
                let file = (path, source);
                self.selected_file = Some(file);
                // Loading, with no scrollable meanwhile: the new one starts at the top.
                self.diff = None;
                self.diff_scroll_y = 0.0;
                return self.load_diff();
            }
            Message::DiffScrolled(y) => self.diff_scroll_y = y,
            Message::DiffResized(height) => self.diff_viewport_height = height,
            Message::DiffPressed(press) => self.diff_pressed(press),
            Message::DiffDragged(drag) => self.diff_dragged(drag),
            Message::DiffReleased => self.diff_released(),
            Message::CopyDiffSelection => return self.copy_diff_selection(),
            Message::SelectAllOfDiff => self.select_all_of_diff(),
            Message::ClearDiffSelection => self.clear_diff_selection(),
            Message::JumpToChange(step) => return self.jump_to_change(step),
            Message::DiffHighlighted(diff, colors) => {
                if let Some(Ok(view)) = &mut self.diff {
                    view.set_colors(&diff, colors.as_deref());
                }
            }
            Message::Stage(path) => return self.act(move |worktree| worktree.stage(&path)),
            Message::ResolveRequested(paths) => {
                if self.dialog_open {
                    return Task::none();
                }
                let Some(worktree) = self.selected_worktree().cloned() else {
                    return Task::none();
                };
                let plan = ResolvePlan {
                    worktree: worktree.path().to_path_buf(),
                    paths,
                };
                // Read on a thread: each file is read from disk to look for markers.
                let paths = plan.paths.clone();
                return on_thread(move || worktree.files_with_conflicts(&paths))
                    .map(move |result| Message::ResolveChecked(plan.clone(), or_crashed(result)));
            }
            Message::ResolveChecked(plan, Ok(unresolved)) if unresolved.is_empty() => {
                return self.resolve(plan);
            }
            Message::ResolveChecked(plan, Ok(unresolved)) => {
                // Another dialog opened while the files were read.
                if self.dialog_open {
                    return Task::none();
                }
                // The same OS dialog as discarding (see `DiscardRequested`).
                let dialog = rfd::AsyncMessageDialog::new()
                    .set_level(MessageLevel::Warning)
                    .set_title("Mark resolved")
                    .set_description(resolve_question(&unresolved))
                    .set_buttons(MessageButtons::YesNo);

                self.dialog_open = true;
                return Task::perform(dialog.show(), move |answer| {
                    Message::ResolveAnswered(plan, answer == MessageDialogResult::Yes)
                });
            }
            Message::ResolveChecked(_, Err(err)) => self.report(Err::<(), _>(err)),
            Message::ResolveAnswered(plan, confirmed) => {
                self.dialog_open = false;
                if confirmed {
                    return self.resolve(plan);
                }
            }
            Message::AbortMergeRequested => {
                if self.dialog_open {
                    return Task::none();
                }
                let (Some(worktree), Some(Ok(status))) = (self.selected_worktree(), &self.status)
                else {
                    return Task::none();
                };
                let Some(merge) = &status.merge else {
                    return Task::none();
                };
                // The same OS dialog as discarding (see `DiscardRequested`).
                let dialog = rfd::AsyncMessageDialog::new()
                    .set_level(MessageLevel::Warning)
                    .set_title("Abort merge")
                    .set_description(format!(
                        "Abort merging {}? Its changes, and the conflicts you've resolved, \
                         will be lost.\n\n{WARNING}",
                        merge.name
                    ))
                    .set_buttons(MessageButtons::YesNo);

                // For this worktree, whichever is selected by the time it's answered.
                let worktree = worktree.path().to_path_buf();
                self.dialog_open = true;
                return Task::perform(dialog.show(), move |answer| {
                    Message::AbortMergeAnswered(worktree, answer == MessageDialogResult::Yes)
                });
            }
            Message::AbortMergeAnswered(worktree, confirmed) => {
                self.dialog_open = false;
                let worktree = match &self.workspace {
                    Ok(workspace) if confirmed => workspace.find_worktree(&worktree).cloned(),
                    _ => None,
                };
                if let Some(worktree) = worktree {
                    return in_order(move || worktree.abort_merge())
                        .map(|result| Message::ActionDone(or_crashed(result)));
                }
            }
            Message::Unstage(path) => return self.act(move |worktree| worktree.unstage(&path)),
            Message::StageAll => {
                // The Changes group's files as listed now, and not the merge changes:
                // `git add -A` would mark those resolved too (see `stage_paths`).
                let Some(Ok(status)) = &self.status else {
                    return Task::none();
                };
                let paths: Vec<String> = status
                    .files
                    .iter()
                    .filter(|file| file.unstaged.is_some())
                    .map(|file| file.path.clone())
                    .collect();
                return self.act(move |worktree| worktree.stage_paths(&paths));
            }
            Message::UnstageAll => return self.act(Worktree::unstage_all),
            Message::CommitMessageEdited(action) => {
                self.commit_message.perform(action);
            }
            // One at a time: a second click (or ⌘/Ctrl+Enter) while one runs does nothing.
            Message::Commit if !self.committing => {
                if let Some(worktree) = self.selected_worktree().cloned() {
                    self.committing = true;
                    let message = self.commit_message.text();
                    return in_order(move || {
                        let result = worktree.commit(&message);
                        (message, result)
                    })
                    .map(|done| {
                        let (message, result) =
                            done.unwrap_or_else(|| (String::new(), Err(thread_crashed())));
                        Message::Committed(message, result)
                    });
                }
            }
            Message::Commit => {} // one is already running
            Message::FetchAll => {
                if let Ok(workspace) = &self.workspace {
                    let repos = workspace.repos().to_vec();
                    let count = repos.len();
                    return on_thread(move || Repo::fetch_all(&repos))
                        .map(move |result| Message::Fetched(count, or_crashed(result)));
                }
            }
            Message::Fetched(count, result) => {
                match fetched_message(count) {
                    Some(message) => {
                        let done = Confirmation {
                            message,
                            about: Topic::FetchAll,
                        };
                        self.confirm(result, done);
                    }
                    None => self.report(result),
                }
                // `fetch --prune` can make upstreams gone in any worktree, so rescan
                // everything rather than just the selected status.
                return self.rescan();
            }
            // One push/pull at a time: the button is disabled while one runs, and these
            // guards also cover a message that was already queued.
            Message::Sync if self.remote_op.is_none() => {
                if let Some(worktree) = self.selected_worktree().cloned() {
                    self.remote_op = Some((RemoteOp::Sync, Instant::now()));
                    let done = self.remote_confirmation(RemoteOp::Sync, worktree.path());
                    // In order: a pull changes the worktree, like staging does.
                    return in_order(move || worktree.sync())
                        .map(move |result| Message::Synced(done.clone(), or_crashed(result)));
                }
            }
            Message::Synced(done, result) => {
                self.remote_op = None;
                self.confirm(result, done);
                return self.load_status();
            }
            Message::Publish if self.remote_op.is_none() => {
                if let Some(worktree) = self.selected_worktree().cloned() {
                    self.remote_op = Some((RemoteOp::Publish, Instant::now()));
                    let done = self.remote_confirmation(RemoteOp::Publish, worktree.path());
                    // Not in order: a push changes nothing in the worktree, so staging
                    // and committing needn't wait for the network.
                    return on_thread(move || worktree.publish())
                        .map(move |result| Message::Published(done.clone(), or_crashed(result)));
                }
            }
            Message::Published(done, result) => {
                self.remote_op = None;
                self.confirm(result, done);
                return self.load_status();
            }
            Message::DiscardRequested(scope) => {
                // One dialog at a time: a second click while one is open does nothing.
                if self.dialog_open {
                    return Task::none();
                }
                let Some(plan) = self.discard_plan(scope) else {
                    return Task::none();
                };
                // The OS's own dialog: unmissable, and it can't be clicked through by
                // accident. Yes/No rather than custom labels, which Windows only shows
                // with extra setup.
                let dialog = rfd::AsyncMessageDialog::new()
                    .set_level(MessageLevel::Warning)
                    .set_title("Discard changes")
                    .set_description(discard_question(&plan))
                    .set_buttons(MessageButtons::YesNo);

                self.dialog_open = true;
                return Task::perform(dialog.show(), move |answer| {
                    Message::DiscardAnswered(plan, answer == MessageDialogResult::Yes)
                });
            }
            Message::DiscardAnswered(plan, confirmed) => {
                self.dialog_open = false;
                // The worktree the plan was made for, looked up by path: not whichever
                // one happens to be selected now.
                let worktree = match &self.workspace {
                    Ok(workspace) if confirmed => workspace.find_worktree(&plan.worktree).cloned(),
                    _ => None,
                };
                if let Some(worktree) = worktree {
                    return in_order(move || worktree.discard(&plan.files))
                        .map(|result| Message::ActionDone(or_crashed(result)));
                }
            }
            Message::Sync | Message::Publish => {} // one is already running
            // Mostly nothing to update, the redraw is the point; but a selection dragged
            // past the diff's edge scrolls it.
            Message::Tick => return self.autoscroll_diff(),
            Message::RemovalRequested(removal) => {
                if self.dialog_open {
                    return Task::none();
                }
                let Some(plan) = self.removal_plan(removal) else {
                    return Task::none();
                };
                // Nothing uncommitted means nothing to lose: no question asked.
                if plan.changes == 0 {
                    return self.remove(plan, false);
                }
                // The same OS dialog as discarding (see `DiscardRequested`).
                let dialog = rfd::AsyncMessageDialog::new()
                    .set_level(MessageLevel::Warning)
                    .set_title(match removal {
                        Removal::Worktree => "Remove worktree",
                        Removal::Branch => "Delete branch",
                    })
                    .set_description(removal_question(&plan))
                    .set_buttons(MessageButtons::YesNo);

                self.dialog_open = true;
                return Task::perform(dialog.show(), move |answer| {
                    Message::RemovalAnswered(plan, answer == MessageDialogResult::Yes)
                });
            }
            Message::RemovalAnswered(plan, confirmed) => {
                self.dialog_open = false;
                if confirmed {
                    return self.remove(plan, true);
                }
            }
            Message::ToggleSection(section) => {
                // `remove` is false when it wasn't collapsed: then collapse it.
                let open = self.collapsed.remove(&section);
                if !open {
                    self.collapsed.insert(section.clone());
                }
                // From wherever it is: a click mid-fold turns it back from there.
                self.folds
                    .entry(section)
                    .or_insert_with(|| {
                        Animation::new(!open)
                            .duration(motion::DURATION)
                            .easing(motion::EASING)
                    })
                    .go_mut(open, self.now);
            }
            Message::ArchiveRepo(repo) => {
                // An archived repo's worktrees aren't listed or refreshed any more, so
                // its selected worktree would be left on screen going stale.
                let task = if self
                    .selected_repo()
                    .is_some_and(|selected| selected.path() == repo)
                {
                    self.select_worktree(None)
                } else {
                    Task::none()
                };
                // Moved rather than rescanned: a rescan runs git in every repo, which
                // takes most of a second. One that's running read the old archived
                // list, so it would put the repo back: it's redone.
                if let Ok(workspace) = &mut self.workspace {
                    workspace.archive(&repo);
                }
                // Its worktrees' shells too: they're not listed any more.
                let task = Task::batch([task, self.end_archived_shells(&repo)]);
                self.invalidate_scans();
                // Its row is gone, so its `on_exit` never comes: without this, the repo
                // would come back from the Archived list showing its ⋯ button.
                if self.hovered_repo.as_ref() == Some(&repo) {
                    self.hovered_repo = None;
                }
                self.menu = None;
                self.state.sidebar.archived.insert(repo);
                self.save_state("the archived repos");
                return task;
            }
            Message::UnarchiveRepo(repo) => {
                // Only this repo is reopened. The watcher picks its worktrees up, since
                // the list it's keyed on changes.
                let result = match &mut self.workspace {
                    Ok(workspace) => workspace.unarchive(&repo),
                    Err(_) => Ok(()),
                };
                // A repo git can't open stays archived, so the list and the file agree.
                if result.is_ok() {
                    self.state.sidebar.archived.remove(&repo);
                    self.save_state("the archived repos");
                    // As when archiving: a running rescan read the old archived list.
                    self.invalidate_scans();
                }
                self.report(result);
            }
            Message::RepoHovered { repo, hovered } => {
                if hovered {
                    self.hovered_repo = Some(repo);
                } else if self.hovered_repo.as_ref() == Some(&repo) {
                    // Only the row being left: when moving between rows, the next one's
                    // enter may arrive before this exit.
                    self.hovered_repo = None;
                }
            }
            Message::RepoMenuToggled(repo) => self.toggle_menu(OpenMenu::Repo(repo)),
            Message::ThemeMenuToggled => self.toggle_menu(OpenMenu::Theme),
            Message::MenuDismissed => self.menu = None,
            Message::Theme(edit) => self.edit_theme(edit),
            // The menu stays open, so the new pick shows in its swatches.
            Message::RepoColorPicked(repo, color) => {
                self.state.sidebar.repo_colors.insert(repo, color);
                self.save_state("the repo's color");
            }
            Message::ToggleArchived => {
                self.state.sidebar.archived_open = !self.state.sidebar.archived_open;
                self.save_state("the Archived list's state");
            }
            Message::DismissToast(id) => self.toasts.dismiss(id, self.now),
            Message::ToastHovered(id, hovered) => self.toasts.hover(id, hovered, self.now),
            Message::ToastMessageAction(id, action) => self.toasts.act(id, action),
            Message::WindowFocused(focused) => self.toasts.set_focused(focused, self.now),
            Message::DividerGrabbed(divider) => {
                self.dragging = Some((divider, self.state.panels));
            }
            Message::DividerDragged(cursor) => match self.dragging {
                Some((Divider::Terminal, _)) => {
                    self.state.terminal = TerminalHeight::dragged(cursor.y, self.window_height);
                }
                Some((divider, start)) => {
                    self.state.panels = start.dragged(divider, cursor.x, self.window_width);
                }
                None => {}
            },
            Message::DividerReleased => {
                // Saved once, when the drag ends, rather than on every move.
                let what = match self.dragging.take() {
                    Some((Divider::Terminal, _)) => "the terminal's height",
                    _ => "the panel widths",
                };
                self.save_state(what);
            }
            Message::WindowResized(size) => {
                self.window_width = size.width;
                self.window_height = size.height;
            }
            Message::ToggleTerminal => return self.toggle_terminal(),
            Message::EndTerminal => {
                if let Some(worktree) = self.selected_worktree_path.clone() {
                    return self.end_shell(&worktree);
                }
            }
            Message::Terminal(event) => return self.terminal_event(event),
            Message::TerminalScrolled(terminal, offset) => self.scroll_terminal(terminal, offset),
            Message::FocusTerminal(terminal) => return self.focus_terminal(terminal),
            Message::TerminalEnded(id) => {
                self.ended_terminals.retain(|terminal| terminal.id != id);
                // Its shell is on its way out: a removal waiting on it can go.
                if let Some((plan, force)) = self.removals_after_shells.remove(&id) {
                    return self.start_removal(plan, force, true);
                }
            }
        }
        Task::none()
    }

    /// Shows a failed action's error in a toast. Success shows nothing (the actions
    /// that confirm it use `confirm`). Like VS Code's error notifications, the toast
    /// stays until it's closed (or pushed out by newer ones, see `toast::Toasts::push`),
    /// so it can't vanish before it's read.
    fn report<T>(&mut self, result: Result<T, GitError>) {
        if let Err(err) = result {
            self.show_error(err.into());
        }
    }

    /// Like `report`, for an action whose success is worth telling (a push, a fetch):
    /// then `done` shows in a toast that closes itself, and closes the error the same
    /// action left open last time. The error, if it fails again, is about it too.
    fn confirm(&mut self, result: Result<(), GitError>, done: Confirmation) {
        let (kind, message) = match result {
            Ok(()) => (ToastKind::Done, done.message),
            Err(err) => (ToastKind::Error, AppError::from(err).to_string()),
        };
        self.toasts.push(kind, message, Some(done.about), self.now);
    }

    /// What the Sync or Publish of `worktree` (the selected one) confirms once it's
    /// through. Worked out when it's clicked, so it still names the right branch if the
    /// selection changes while it runs.
    fn remote_confirmation(&self, op: RemoteOp, worktree: &Path) -> Confirmation {
        let status = match &self.status {
            Some(Ok(status)) => Some(status),
            _ => None,
        };
        let branch = status
            .and_then(|status| status.branch.as_deref())
            .unwrap_or("HEAD");
        let message = match (op, status.and_then(|status| status.upstream.as_ref())) {
            (RemoteOp::Publish, _) => format!("Published {branch} to origin."),
            (RemoteOp::Sync, Some(upstream)) => {
                format!("Synced {branch} with {}.", upstream.name)
            }
            (RemoteOp::Sync, None) => format!("Synced {branch}."),
        };
        Confirmation {
            message,
            about: Topic::Remote(worktree.to_path_buf()),
        }
    }

    fn show_error(&mut self, error: AppError) {
        self.toasts
            .push(ToastKind::Error, error.to_string(), None, self.now);
    }

    /// Writes `state.toml`. A failure is shown in a toast, naming `what` wasn't saved;
    /// the change still applies until the app closes.
    fn save_state(&mut self, what: &str) {
        if let Err(err) = self.state.save() {
            self.show_error(AppError::Message(format!("Couldn't save {what}: {err}")));
        }
    }

    /// Watches every worktree's folder so the app refreshes itself after edits or
    /// terminal git commands; also follows the window's size, the cursor while a
    /// divider is dragged, the diff's change shortcuts, and the shells' output.
    pub fn subscription(&self) -> Subscription<Message> {
        // Always on, even without a workspace: the window reports its first size once,
        // when it opens.
        let window_size = panels::window_size();
        let drag = match self.dragging {
            Some(_) => panels::drag_events(),
            None => Subscription::none(),
        };

        let focus = toast::window_focus();
        let terminal_output = self.terminal_subscriptions();

        let Ok(workspace) = &self.workspace else {
            return Subscription::batch([window_size, drag, focus, terminal_output]);
        };

        let mut paths: Vec<PathBuf> = workspace
            .repos()
            .iter()
            .flat_map(|repo| repo.worktrees())
            .map(|worktree| worktree.path().to_path_buf())
            .collect();
        // Sorted so the same worktrees always hash the same, and iced keeps the
        // running watcher instead of restarting it on every refresh.
        paths.sort();

        // A message per frame only while a Sync/Publish runs or the diff is loading, to
        // animate their spinners, while a section folds, while a toast comes, goes or
        // counts down (which also closes it in time, see `Toasts::expire`), while a
        // change jumped to flashes, while a selection is dragged past the diff's edge, or
        // while the terminal opens or closes; idle, the app draws nothing.
        let moving = self.remote_op.is_some()
            || self.diff_loading_for().is_some()
            || self.is_folding()
            || self.is_terminal_folding()
            || self.toasts.is_moving(self.now)
            || matches!(&self.diff, Some(Ok(diff)) if diff.is_flashing(self.now))
            || self.diff_autoscrolls();
        let spinner = if moving {
            window::frames().map(|_| Message::Tick)
        } else {
            Subscription::none()
        };

        Subscription::batch([
            watch::subscription(paths),
            spinner,
            window_size,
            drag,
            focus,
            diff::change_shortcuts(),
            diff::selection_shortcuts(),
            terminal::shortcut(),
            terminal_output,
        ])
    }

    /// iced's theme: asked for by iced (see main.rs), a cheap clone of a shared one.
    pub fn theme(&self) -> Theme {
        self.iced_theme.clone()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let c = &self.colors;
        let body: Element<'_, Message> = match &self.workspace {
            // No root yet, or it can't be read (moved, deleted): offer to pick one.
            Err(err) => {
                let color = if self.root.is_some() {
                    c.danger
                } else {
                    c.text_muted
                };

                container(
                    column![
                        empty_state(err.to_string(), color),
                        button(
                            text("Choose folder…")
                                .font(fonts::UI_SEMIBOLD)
                                .height(Fill)
                                .center(),
                        )
                        .on_press(Message::ChooseRoot)
                        .height(layouts::PRIMARY_BUTTON_HEIGHT)
                        .padding([0.0, 16.0])
                        .style(theme::primary_button(c)),
                    ]
                    .align_x(Center),
                )
                .center(Fill)
                .into()
            }
            Ok(workspace) => {
                let widths = self.state.panels.fitted(self.window_width);
                // The dividers' grab areas lie over the panels rather than between them.
                stack![
                    row![
                        container(self.sidebar(workspace))
                            .width(widths.sidebar)
                            .height(Fill),
                        rule::vertical(1).style(theme::divider(c)),
                        container(self.changes_panel())
                            .width(widths.changes)
                            .height(Fill)
                            .style(theme::background(c.panel)),
                        rule::vertical(1).style(theme::divider(c)),
                        // The terminal's grab area lies over the diff and the terminal
                        // too, as a second layer that's always there (empty while the
                        // terminal isn't open), so the diff keeps its state, its scroll
                        // offset, when the terminal opens or closes.
                        stack![
                            column![
                                container(self.diff_panel()).width(Fill).height(Fill),
                                self.terminal_panel(),
                            ],
                            self.terminal_handle(),
                        ]
                        .width(Fill),
                    ]
                    .height(Fill),
                    panels::handles(widths),
                ]
                .into()
            }
        };

        let window = column![
            self.top_bar(),
            rule::horizontal(1).style(theme::divider(c)),
            body
        ];

        // The toasts float over the window as a second layer, and while a divider is
        // dragged its overlay goes on top of everything. The window stays the first
        // layer either way, so its widgets keep their state (scroll offsets, the commit
        // box's cursor) when the toasts or a drag come or go.
        let mut layers = stack![window].width(Fill).height(Fill);
        if let Some(toasts) = self.toasts.view(c, self.now) {
            layers = layers.push(toasts);
        }
        if let Some((divider, _)) = self.dragging {
            layers = layers.push(panels::drag_overlay(divider));
        }
        layers.into()
    }

    fn top_bar(&self) -> Element<'_, Message> {
        let c = &self.colors;
        let bar_button = |icon_bytes: &'static [u8], label: &'static str, message: Message| {
            button(
                row![icon(icon_bytes, icon_sizes::BUTTON, c.text), text(label)]
                    .spacing(6)
                    .height(Fill)
                    .align_y(Center),
            )
            .on_press(message)
            .height(layouts::BUTTON_HEIGHT)
            .padding([0.0, 12.0])
            .style(theme::outline_button(c))
        };

        container(
            row![
                text("Git Reviewer")
                    .font(fonts::UI_SEMIBOLD)
                    .size(text_sizes::TITLE),
                // The root path doubles as the button to change it.
                button(
                    text(
                        self.root
                            .as_ref()
                            .map(|root| root.display().to_string())
                            .unwrap_or_else(|| "Choose folder…".to_string())
                    )
                    // Same size as the title: in a centered row, text of different sizes
                    // sits at different baselines (~0.8px apart for 16 vs 14 in Segoe UI).
                    .size(text_sizes::TITLE)
                    .color(c.text_muted),
                )
                .on_press(Message::ChooseRoot)
                .padding([4.0, 8.0])
                .style(theme::list_row(c, false)),
                space().width(Fill),
                self.theme_button(),
                bar_button(icons::DOWNLOAD, "Fetch all", Message::FetchAll),
                bar_button(icons::ROTATE_CW, "Refresh", Message::Refresh),
            ]
            .spacing(12)
            .align_y(Center),
        )
        .height(layouts::TOP_BAR_HEIGHT)
        .padding([0.0, layouts::PANEL_PADDING_X])
        .align_y(Center)
        .style(theme::background(c.top_bar))
        .into()
    }

    /// Reads the selected worktree's status, and how far it is from its base, on a
    /// thread of its own (see `on_thread`). It comes back as `Message::StatusLoaded`,
    /// which then reloads the selected file's diff (see `retarget_selected_file`).
    fn load_status(&mut self) -> Task<Message> {
        self.status_request += 1;
        let Some(worktree) = self.selected_worktree().cloned() else {
            self.status = None;
            self.base_counts = None;
            self.base_error = None;
            return Task::none();
        };

        // A base set in the config wins over the repo's origin/HEAD.
        let configured_base = self
            .selected_repo()
            .and_then(|repo| self.config.base_for(repo.name()))
            .map(String::from);
        let repo = self.selected_repo().cloned();
        let request = self.status_request;
        on_thread(move || {
            let base_is_configured = configured_base.is_some();
            let base = configured_base.or_else(|| repo.and_then(|repo| repo.default_base()));
            LoadedStatus {
                status: worktree.status_with_merge(),
                base: base.map(|base| {
                    let counts = worktree.ahead_behind(&base);
                    (base, counts)
                }),
                base_is_configured,
            }
        })
        .map(move |loaded| Message::StatusLoaded(request, loaded))
    }

    /// Shows a status `load_status` read.
    fn apply_status(&mut self, loaded: LoadedStatus) {
        self.status = Some(loaded.status);
        self.prefill_merge();

        // Keep the selected row's sidebar badges in sync with what was just loaded,
        // so stage/unstage/commit update the pill without a full rescan.
        if let (Some(status), Some(path), Ok(workspace)) = (
            &self.status,
            &self.selected_worktree_path,
            &mut self.workspace,
        ) && let Some(worktree) = workspace.find_worktree_mut(path)
        {
            worktree.set_cached_status(status.as_ref().ok().cloned());
        }

        self.base_error = None;
        self.base_counts = match loaded.base {
            Some((base, Ok(counts))) => Some((base, counts)),
            Some((base, Err(_))) => {
                // A configured base that doesn't resolve is a typo in the config: say
                // so, instead of quietly treating every branch as unmerged.
                if loaded.base_is_configured {
                    let repo = self.selected_repo().map_or("", |repo| repo.name());
                    self.base_error = Some(format!(
                        "Base `{base}` for {repo} in config.toml's [bases] not found, so \
                         Del. branch stays off"
                    ));
                }
                None
            }
            None => None,
        };
        // Told in a toast once per broken base, not on every refresh (each file change
        // reads the status again), so closing the toast sticks. The Refresh button,
        // which re-reads the config, forgets it, so a base still broken is told again.
        if let Some(problem) = self.base_error.clone()
            && self.reported_base_error.as_ref() != Some(&problem)
        {
            self.show_error(AppError::Message(problem.clone()));
            self.reported_base_error = Some(problem);
        }
    }

    /// Puts a merge's message (git's "Merge branch …") in the empty commit box, as VS
    /// Code does, once per merge. When the selected worktree has no merge any more (it
    /// was committed or aborted, or another worktree was selected), a message put there
    /// that wasn't edited is taken out again.
    fn prefill_merge(&mut self) {
        let Some(Ok(status)) = &self.status else {
            return;
        };
        match &status.merge {
            Some(merge) => {
                let done = self
                    .merge_prefill
                    .as_ref()
                    .is_some_and(|(head, _)| *head == merge.head);
                let text = self.commit_message.text();
                // Another merge's message, unedited (another worktree mid-merge was
                // selected): this one's takes its place.
                let other_merge = self
                    .merge_prefill
                    .as_ref()
                    .is_some_and(|(_, prefilled)| *prefilled == text);
                let empty = text.trim().is_empty() || other_merge;
                if !done && empty && !merge.message.is_empty() {
                    self.commit_message = text_editor::Content::with_text(&merge.message);
                    // As the box reads it back, which may differ from what was put in
                    // (a trailing newline).
                    let text = self.commit_message.text();
                    self.merge_prefill = Some((merge.head.clone(), text));
                }
            }
            None => {
                if let Some((_, text)) = self.merge_prefill.take()
                    && self.commit_message.text() == text
                {
                    self.commit_message = text_editor::Content::new();
                }
            }
        }
    }

    /// Runs a git action that changes the selected worktree (stage, unstage...) in
    /// order on the git thread (see `in_order`). `Message::ActionDone` follows.
    fn act(
        &self,
        action: impl FnOnce(&Worktree) -> Result<(), GitError> + Send + 'static,
    ) -> Task<Message> {
        let Some(worktree) = self.selected_worktree().cloned() else {
            return Task::none();
        };
        in_order(move || action(&worktree)).map(|result| Message::ActionDone(or_crashed(result)))
    }

    /// After anything that changes the index (stage, unstage, commit, refresh), keeps the
    /// selected file on the side it was showing if that side still exists, otherwise
    /// moves it to its other side, or clears the selection once the file has no changes.
    /// Deriving this from the new status (instead of from the action) means a failed git
    /// command leaves the selection alone. The `Task` reloads the diff.
    fn retarget_selected_file(&mut self) -> Task<Message> {
        // No readable status (worktree gone, git failing): nothing to show a diff of.
        let Some(Ok(status)) = &self.status else {
            self.selected_file = None;
            self.diff = None;
            return Task::none();
        };
        let Some((path, source)) = &self.selected_file else {
            return Task::none();
        };

        let entry = status.files.iter().find(|file| file.path == *path);
        let conflicted = entry
            .and_then(|file| file.conflict)
            .map(|_| DiffSource::Conflicted);
        let staged = entry
            .and_then(|file| file.staged)
            .map(|_| DiffSource::Staged);
        let unstaged = entry.and_then(|file| file.unstaged).map(|kind| match kind {
            ChangeKind::Untracked => DiffSource::Untracked,
            _ => DiffSource::Unstaged,
        });
        // A conflicted file has no other side, and once it's resolved it's on the staged
        // side (or none, if it ended up as it was).
        let new_source = match source {
            DiffSource::Conflicted => conflicted.or(staged).or(unstaged),
            DiffSource::Staged => staged.or(unstaged).or(conflicted),
            DiffSource::Unstaged | DiffSource::Untracked => unstaged.or(staged).or(conflicted),
        };

        match new_source {
            Some(new_source) => {
                self.selected_file = Some((path.clone(), new_source));
                self.load_diff()
            }
            None => {
                self.selected_file = None;
                self.diff = None;
                Task::none()
            }
        }
    }

    /// Reads the selected file's diff again, on a thread of its own (see `on_thread`).
    /// It comes back as `Message::DiffLoaded` (see `show_diff`); its colors come after
    /// that, from `update`.
    fn load_diff(&mut self) -> Task<Message> {
        self.diff_request += 1;
        let (Some(worktree), Some(file)) = (
            self.selected_worktree().cloned(),
            self.selected_file.clone(),
        ) else {
            return Task::none();
        };

        // The spinner's clock starts for a file (or side) that isn't on screen yet. A
        // reload of the one shown, even one still loading, keeps it running.
        if !matches!(&self.diff, Some(Ok(view)) if view.is_of(&file.0, file.1)) {
            self.diff_requested_at = Instant::now();
        }

        let request = self.diff_request;
        let (path, source) = file.clone();
        on_thread(move || worktree.diff(&path, source))
            .map(move |diff| Message::DiffLoaded(request, file.clone(), diff))
    }

    /// Shows a diff `load_diff` read, of `source`'s side of the file at `path`.
    fn show_diff(&mut self, path: &str, source: DiffSource, diff: Result<Diff, GitError>) {
        match diff {
            // Nothing changed (most refreshes): keep what's on screen, colors and all.
            Ok(diff) if matches!(&self.diff, Some(Ok(view)) if view.shows(path, source, &diff)) => {
            }
            Ok(diff) => {
                let new = DiffView::new(path, source, diff);
                match &mut self.diff {
                    // The file on screen changed: it stays until the new version is
                    // ready (see `DiffView::replace_when_highlighted`).
                    Some(Ok(view))
                        if view.is_of(path, source) && !view.is_loading() && new.is_loading() =>
                    {
                        view.replace_when_highlighted(new);
                    }
                    _ => {
                        // The scrollable (and where it's scrolled to) only carries over
                        // if both diffs are shown. Otherwise one isn't there for a while
                        // (an error, or a loading diff, sits in its place), and the new
                        // one starts at the top.
                        let shown = matches!(&self.diff, Some(Ok(view)) if !view.is_loading());
                        let keeps_scrollable = shown && !new.is_loading();
                        if !keeps_scrollable {
                            self.diff_scroll_y = 0.0;
                        }
                        self.diff = Some(Ok(new));
                    }
                }
            }
            Err(err) => self.diff = Some(Err(err)),
        }
    }

    /// How long the selected file's code has been loading (read, then highlighted),
    /// counted from when it was asked for; `None` while it's shown, or there's none.
    fn diff_loading_for(&self) -> Option<Duration> {
        let loading = match (&self.selected_file, &self.diff) {
            (Some(_), None) => true,
            (_, Some(Ok(diff))) => diff.is_loading(),
            _ => false,
        };
        loading.then(|| self.diff_requested_at.elapsed())
    }

    fn is_open(&self, section: &Section) -> bool {
        !self.collapsed.contains(section)
    }

    /// How far open `section` is drawn now: 0 folded away, 1 open, and in between while
    /// it folds.
    fn fold(&self, section: &Section) -> f32 {
        match self.folds.get(section) {
            Some(animation) => animation.interpolate(0.0, 1.0, self.now),
            None if self.is_open(section) => 1.0,
            None => 0.0,
        }
    }

    fn is_folding(&self) -> bool {
        self.folds
            .values()
            .any(|animation| animation.is_animating(self.now))
    }

    fn selected_worktree(&self) -> Option<&Worktree> {
        match (&self.selected_worktree_path, &self.workspace) {
            (Some(selected), Ok(workspace)) => workspace.find_worktree(selected),
            _ => None,
        }
    }

    fn selected_repo(&self) -> Option<&Repo> {
        match (&self.selected_worktree_path, &self.workspace) {
            (Some(selected), Ok(workspace)) => workspace.find_repo(selected),
            _ => None,
        }
    }
}

/// Closes every confirmation dialog's text.
const WARNING: &str = "This can't be undone.";

/// The removal confirmation, saying what will be lost.
fn removal_question(plan: &RemovalPlan) -> String {
    let action = match plan.removal {
        Removal::Worktree => format!("Remove the worktree {}?", plan.name),
        Removal::Branch => format!("Remove the worktree and delete the branch {}?", plan.name),
    };
    let changes = match plan.changes {
        1 => "1 uncommitted change".to_string(),
        count => format!("{count} uncommitted changes"),
    };
    format!("{action} Its {changes} will be lost.\n\n{WARNING}")
}

/// What Fetch all confirms once it's through `repos` repos; nothing with none.
fn fetched_message(repos: usize) -> Option<String> {
    match repos {
        0 => None,
        1 => Some("Fetched 1 repo.".to_string()),
        count => Some(format!("Fetched all {count} repos.")),
    }
}

/// Asks before marking files resolved that still have conflicts in them, like VS Code.
fn resolve_question(unresolved: &[String]) -> String {
    match unresolved {
        [path] => format!("{path} still has merge conflicts in it. Mark it resolved anyway?"),
        files => format!(
            "{} files still have merge conflicts in them. Mark them resolved anyway?",
            files.len()
        ),
    }
}

/// The discard confirmation, saying exactly what the plan will lose.
fn discard_question(plan: &DiscardPlan) -> String {
    match plan.files.as_slice() {
        [(path, true)] => format!("Delete the untracked file {path}?\n\n{WARNING}"),
        [(path, false)] => format!("Discard the changes in {path}?\n\n{WARNING}"),
        files => {
            let untracked = files.iter().filter(|(_, untracked)| *untracked).count();
            let count = files.len();
            match untracked {
                0 => format!("Discard the changes in {count} files?\n\n{WARNING}"),
                _ => format!(
                    "Discard the changes in {count} files? {untracked} of them are \
                     untracked and will be deleted.\n\n{WARNING}"
                ),
            }
        }
    }
}

/// What the error toast (and the empty window, when there's no workspace) shows.
#[derive(Debug, Clone)]
pub enum AppError {
    /// A failed git command, shown with git's own message.
    Git(GitError),
    /// The app's own problems (config, file watcher, root folder), shown as written.
    Message(String),
}

impl From<GitError> for AppError {
    fn from(err: GitError) -> Self {
        AppError::Git(err)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Git(err) => err.fmt(f),
            AppError::Message(message) => f.write_str(message),
        }
    }
}

fn config_error(err: ConfigError) -> AppError {
    AppError::Message(format!("Config: {err}"))
}

/// The workspace under `root`, or why there isn't one. The `archived` repos (by folder)
/// are opened without their statuses.
fn scan_root(root: Option<&Path>, archived: &BTreeSet<PathBuf>) -> Result<Workspace, AppError> {
    match root {
        // A relative root (hand-written in the config) would depend on where the app
        // was launched from, which for a macOS app opened from Finder is `/`.
        Some(root) if root.is_relative() => Err(AppError::Message(format!(
            "Config: root `{}` must be an absolute path",
            root.display()
        ))),
        Some(root) => Workspace::scan(root, |repo| archived.contains(repo)).map_err(AppError::from),
        None => Err(AppError::Message(
            "No folder to show yet. Choose the folder that holds your repos.".to_string(),
        )),
    }
}

/// A centered, muted message for panels with nothing to show (shared by the panels).
fn empty_state<'a>(message: impl Into<String>, color: Color) -> Container<'a, Message> {
    container(text(message.into()).color(color).center()).padding([24.0, 8.0])
}

/// A task that runs `work` on a thread of its own and produces its result, or `None` if
/// the thread panicked (its panic message is printed).
///
/// Blocking work (git, highlighting) can't just go in a `Task::perform` `async` block:
/// iced polls a new task once on the UI thread, before its thread pool sees it
/// (iced_winit's `update`), so work that never waits would run right there and freeze
/// the app. Waiting on the channel makes that first poll return at once. (iced's own
/// `task::blocking` does the same, but iced 0.14 doesn't make it public.)
fn on_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Task<Option<T>> {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || {
        // An error only means nothing waits for the result any more.
        let _ = sender.send(work());
    });
    Task::perform(receiver, Result::ok)
}

/// A task that runs `work` on the app's git thread, after everything given to it
/// before, and produces its result, or `None` if `work` panicked (its panic message is
/// printed; the thread carries on with the next job).
///
/// For git actions that change a repo (stage, commit, discard, pull...). Two of those at
/// once would clash on git's `index.lock`, the second failing; one at a time, they also
/// happen in the order they were clicked. (Reads go through `on_thread` instead: they
/// take no lock, see `GIT_OPTIONAL_LOCKS` in `git::Git::run`.)
fn in_order<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Task<Option<T>> {
    type Job = Box<dyn FnOnce() + Send>;
    static GIT_THREAD: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        thread::spawn(move || {
            for job in jobs {
                // A panicking job drops its result's sender, which says so (`None`).
                let _ = panic::catch_unwind(AssertUnwindSafe(job));
            }
        });
        sender
    });

    let (sender, receiver) = oneshot::channel();
    let job: Job = Box::new(move || {
        // An error only means nothing waits for the result any more.
        let _ = sender.send(work());
    });
    // Fails only if the git thread is gone, which `catch_unwind` prevents; the job's
    // dropped sender would then say `None`, like a panic.
    let _ = GIT_THREAD.send(job);
    Task::perform(receiver, Result::ok)
}

/// The result of git work done on another thread (see `on_thread` and `in_order`):
/// `None`, from a thread that panicked, becomes an error saying so.
fn or_crashed<T>(result: Option<Result<T, GitError>>) -> Result<T, GitError> {
    result.unwrap_or_else(|| Err(thread_crashed()))
}

/// What git work on another thread reports if that thread panicked.
fn thread_crashed() -> GitError {
    GitError::CommandFailed("it stopped unexpectedly (an internal error)".to_string())
}
