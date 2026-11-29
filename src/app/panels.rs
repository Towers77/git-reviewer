//! Draggable panel sizes, like VS Code's sashes: the sidebar and the changes panel each
//! get the width the user drags the divider on their right to, and the diff takes the
//! rest; the terminal gets the height its divider is dragged to, under the diff. Sizes
//! are logical pixels. The panels start at the window's left edge and the terminal ends
//! at its bottom, so a divider's position is simply the cursor's x, or the window's
//! height less the cursor's y.

use iced::event::{self, Status};
use iced::widget::{column, mouse_area, opaque, row, space};
use iced::{Element, Event, Fill, Subscription, mouse, window};
use serde::{Deserialize, Serialize};

use super::{Message, changes};
use crate::theme::layouts;

/// The divider on the right of a panel, or the one over the terminal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Divider {
    Sidebar,
    Changes,
    Terminal,
}

impl Divider {
    /// The cursor over the divider, and while it's dragged.
    fn interaction(self) -> mouse::Interaction {
        match self {
            Divider::Sidebar | Divider::Changes => mouse::Interaction::ResizingHorizontally,
            Divider::Terminal => mouse::Interaction::ResizingVertically,
        }
    }
}

/// The terminal panel's height the user chose, its divider and bar included. A short
/// window may show less (see `fitted`); this stays untouched for when it grows again.
/// Saved in `state.toml`, like `PanelWidths`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalHeight {
    pub height: f32,
}

impl Default for TerminalHeight {
    fn default() -> Self {
        TerminalHeight {
            height: layouts::TERMINAL_DEFAULT_HEIGHT,
        }
    }
}

impl TerminalHeight {
    /// The height shown in a window `window_height` tall: what leaves the diff its
    /// minimum, and never under the terminal's own minimum.
    pub fn fitted(self, window_height: f32) -> f32 {
        // `min` then `max`, not `clamp`, as in `PanelWidths::dragged`.
        self.height
            .min(terminal_room(window_height))
            .max(layouts::TERMINAL_MIN_HEIGHT)
    }

    /// The height after dragging the terminal's divider to `y`, in a window
    /// `window_height` tall.
    pub fn dragged(y: f32, window_height: f32) -> TerminalHeight {
        TerminalHeight {
            height: (window_height - y)
                .min(terminal_room(window_height))
                .max(layouts::TERMINAL_MIN_HEIGHT),
        }
    }
}

/// The most the terminal may take in a window `window_height` tall: everything under
/// the top bar but the diff's minimum.
fn terminal_room(window_height: f32) -> f32 {
    window_height - layouts::TOP_BAR_HEIGHT - layouts::DIVIDER_WIDTH - layouts::DIFF_MIN_HEIGHT
}

/// The widths the user chose. The window may be too narrow to show them in full; then
/// `fitted` gives what's shown, and these stay untouched for when it grows again.
/// Saved in `state.toml`; a missing key there gives that panel's default. Whatever a
/// hand-edited one says is still clamped by `fitted`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelWidths {
    pub sidebar: f32,
    pub changes: f32,
}

impl Default for PanelWidths {
    fn default() -> Self {
        PanelWidths {
            sidebar: layouts::SIDEBAR_DEFAULT_WIDTH,
            changes: layouts::CHANGES_DEFAULT_WIDTH,
        }
    }
}

impl PanelWidths {
    /// The widths that fit in a window `available` wide while leaving the diff its
    /// minimum. The diff gives way first (it's `Fill`), then the changes panel, then the
    /// sidebar, each down to its minimum. Below the sum of the minimums nothing shrinks
    /// further; the window's own minimum size keeps it from getting there.
    pub fn fitted(self, available: f32) -> PanelWidths {
        let room = side_room(available);
        let changes = self
            .changes
            .min(room - self.sidebar)
            .max(changes::min_width());
        let sidebar = self
            .sidebar
            .min(room - changes)
            .max(layouts::SIDEBAR_MIN_WIDTH);

        PanelWidths { sidebar, changes }
    }

    /// The widths after dragging `divider` to `x`, where `self` is the widths when the
    /// drag started. Like VS Code, only the two panels beside the divider change, and
    /// each move is worked out from the start, so dragging back undoes a push:
    /// - the sidebar's divider trades width with the changes panel, so the divider on
    ///   the changes panel's right stays put until that panel is at its minimum; then
    ///   it's pushed along, into the diff;
    /// - the changes panel's divider trades width with the diff going right; going
    ///   left, it squeezes the changes panel to its minimum, then pushes the sidebar's
    ///   divider along.
    ///
    /// Either stops when the panels it squeezes are all at their minimums.
    pub fn dragged(self, divider: Divider, x: f32, available: f32) -> PanelWidths {
        let start = self.fitted(available);
        let room = side_room(available);

        // `min` then `max`, not `clamp`: `clamp` panics when the window is so narrow
        // that the upper bound is below the minimum.
        match divider {
            Divider::Sidebar => {
                let sidebar = x
                    .min(room - changes::min_width())
                    .max(layouts::SIDEBAR_MIN_WIDTH);
                let changes = (start.sidebar + start.changes - sidebar).max(changes::min_width());
                PanelWidths { sidebar, changes }
            }
            Divider::Changes => {
                // Both panels together reach the divider, less the sidebar's own.
                let both = (x - layouts::DIVIDER_WIDTH)
                    .min(room)
                    .max(layouts::SIDEBAR_MIN_WIDTH + changes::min_width());
                let sidebar = start.sidebar.min(both - changes::min_width());
                PanelWidths {
                    sidebar,
                    changes: both - sidebar,
                }
            }
            // Not a width: see `TerminalHeight::dragged`.
            Divider::Terminal => self,
        }
    }
}

/// What the sidebar and changes panel may take together in a window `available` wide:
/// everything but the diff's minimum and the two dividers.
fn side_room(available: f32) -> f32 {
    available - layouts::DIFF_MIN_WIDTH - 2.0 * layouts::DIVIDER_WIDTH
}

/// The window's smallest width: every panel at its minimum, plus the dividers.
pub fn min_window_width() -> f32 {
    layouts::SIDEBAR_MIN_WIDTH
        + changes::min_width()
        + layouts::DIFF_MIN_WIDTH
        + 2.0 * layouts::DIVIDER_WIDTH
}

/// The grab areas, laid over the panels in a `stack`: transparent space with a strip
/// centered on each 1px divider. The strip is wider than the line, so it's easy to hit,
/// and it doesn't move the panels or cover their backgrounds.
pub fn handles<'a>(widths: PanelWidths) -> Element<'a, Message> {
    // How far a strip reaches past each side of its line.
    let overhang = (layouts::DIVIDER_HANDLE_WIDTH - layouts::DIVIDER_WIDTH) / 2.0;

    row![
        space().width(widths.sidebar - overhang),
        handle(Divider::Sidebar),
        space().width(widths.changes - 2.0 * overhang),
        handle(Divider::Changes),
    ]
    .height(Fill)
    .into()
}

fn handle<'a>(divider: Divider) -> Element<'a, Message> {
    mouse_area(space().width(layouts::DIVIDER_HANDLE_WIDTH).height(Fill))
        .on_press(Message::DividerGrabbed(divider))
        .interaction(divider.interaction())
        .into()
}

/// The terminal divider's grab area, laid over the diff's column like `handles`: a strip
/// centered on the 1px line over a terminal panel `height` tall.
pub fn terminal_handle<'a>(height: f32) -> Element<'a, Message> {
    let overhang = (layouts::DIVIDER_HANDLE_WIDTH - layouts::DIVIDER_WIDTH) / 2.0;
    let divider = Divider::Terminal;

    column![
        space().height(Fill),
        mouse_area(space().width(Fill).height(layouts::DIVIDER_HANDLE_WIDTH))
            .on_press(Message::DividerGrabbed(divider))
            .interaction(divider.interaction()),
        space().height(height - layouts::DIVIDER_WIDTH - overhang),
    ]
    .into()
}

/// Laid over the whole window while `divider` is dragged: it keeps the resize cursor
/// wherever the cursor goes, and stops the rows underneath from lighting up or taking
/// clicks, as in VS Code.
pub fn drag_overlay<'a>(divider: Divider) -> Element<'a, Message> {
    opaque(mouse_area(space().width(Fill).height(Fill)).interaction(divider.interaction()))
}

/// The window's size, when it opens and whenever it's resized.
pub fn window_size() -> Subscription<Message> {
    event::listen_with(|event, _status, _window| match event {
        Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::WindowResized(size))
        }
        _ => None,
    })
}

/// The cursor while a divider is dragged. Needed because a `mouse_area` only reports
/// moves and releases over itself, and the cursor soon runs ahead of a 5px strip. Every
/// event counts, even one a widget captured (the overlay captures them all).
pub fn drag_events() -> Subscription<Message> {
    event::listen_with(|event, _status: Status, _window| match event {
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::DividerDragged(position))
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::DividerReleased)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f32 = 2000.0;

    #[test]
    fn test_fitted_keeps_widths_that_fit() {
        let widths = PanelWidths::default();
        assert_eq!(widths.fitted(WIDE), widths);
    }

    #[test]
    fn test_fitted_shrinks_changes_first_then_sidebar() {
        let widths = PanelWidths {
            sidebar: 400.0,
            changes: 400.0,
        };
        // 50px short of fitting: only the changes panel gives way.
        let fitted = widths.fitted(400.0 + 400.0 + layouts::DIFF_MIN_WIDTH + 2.0 - 50.0);
        assert_eq!(fitted.sidebar, 400.0);
        assert_eq!(fitted.changes, 350.0);

        // At the window's minimum: both at their minimums.
        let fitted = widths.fitted(min_window_width());
        assert_eq!(fitted.sidebar, layouts::SIDEBAR_MIN_WIDTH);
        assert_eq!(fitted.changes, changes::min_width());
    }

    #[test]
    fn test_fitted_never_goes_below_minimums() {
        let fitted = PanelWidths::default().fitted(100.0);
        assert_eq!(fitted.sidebar, layouts::SIDEBAR_MIN_WIDTH);
        assert_eq!(fitted.changes, changes::min_width());
    }

    #[test]
    fn test_drag_sidebar_keeps_the_changes_divider_in_place() {
        let start = PanelWidths {
            sidebar: 260.0,
            changes: 400.0,
        };
        // The changes panel takes the difference: its right edge doesn't move.
        let dragged = start.dragged(Divider::Sidebar, 300.0, WIDE);
        assert_eq!(dragged.sidebar, 300.0);
        assert_eq!(dragged.sidebar + dragged.changes, 660.0);

        // Stops at the sidebar's minimum; the changes panel grows by as much.
        let dragged = start.dragged(Divider::Sidebar, 10.0, WIDE);
        assert_eq!(dragged.sidebar, layouts::SIDEBAR_MIN_WIDTH);
        assert_eq!(dragged.sidebar + dragged.changes, 660.0);
    }

    #[test]
    fn test_drag_sidebar_pushes_a_squeezed_changes_panel() {
        let start = PanelWidths {
            sidebar: 260.0,
            changes: 400.0,
        };
        // Past the changes panel's minimum, the panel is pushed along into the diff.
        let dragged = start.dragged(Divider::Sidebar, 600.0, WIDE);
        assert_eq!(dragged.sidebar, 600.0);
        assert_eq!(dragged.changes, changes::min_width());

        // Never past the diff's minimum.
        let dragged = start.dragged(Divider::Sidebar, WIDE, WIDE);
        assert_eq!(
            dragged.sidebar + dragged.changes,
            WIDE - layouts::DIFF_MIN_WIDTH - 2.0
        );

        // Worked out from the start, so dragging back undoes the push.
        assert_eq!(start.dragged(Divider::Sidebar, 260.0, WIDE), start);
    }

    #[test]
    fn test_drag_changes_left_pushes_the_sidebar_divider() {
        let start = PanelWidths {
            sidebar: 400.0,
            changes: 400.0,
        };
        let min = changes::min_width();

        // Squeezed to its minimum, the changes panel pushes the sidebar's divider.
        let x = 300.0 + 1.0 + min;
        let dragged = start.dragged(Divider::Changes, x, WIDE);
        assert_eq!(dragged.changes, min);
        assert_eq!(dragged.sidebar, 300.0);

        // Until the sidebar is at its minimum too.
        let dragged = start.dragged(Divider::Changes, 0.0, WIDE);
        assert_eq!(dragged.sidebar, layouts::SIDEBAR_MIN_WIDTH);
        assert_eq!(dragged.changes, min);

        // Worked out from the start, so dragging back undoes the push.
        let x = 400.0 + 1.0 + 400.0;
        assert_eq!(start.dragged(Divider::Changes, x, WIDE), start);
    }

    #[test]
    fn test_drag_changes_right_stops_at_the_diff_minimum() {
        let dragged = PanelWidths::default().dragged(Divider::Changes, WIDE, WIDE);
        assert_eq!(dragged.sidebar, PanelWidths::default().sidebar);
        assert_eq!(
            dragged.sidebar + dragged.changes,
            WIDE - layouts::DIFF_MIN_WIDTH - 2.0
        );
    }

    /// A window tall enough for any of the terminal heights below.
    const TALL: f32 = 1000.0;

    #[test]
    fn test_terminal_fitted_keeps_a_height_that_fits() {
        assert_eq!(TerminalHeight::default().fitted(TALL), 300.0);
    }

    #[test]
    fn test_terminal_fitted_leaves_the_diff_its_minimum() {
        let height = TerminalHeight { height: 900.0 };
        let below_top_bar = TALL - layouts::TOP_BAR_HEIGHT - 1.0;
        assert_eq!(
            height.fitted(TALL),
            below_top_bar - layouts::DIFF_MIN_HEIGHT
        );
        // Too short for both minimums: the terminal keeps its own.
        assert_eq!(height.fitted(100.0), layouts::TERMINAL_MIN_HEIGHT);
    }

    #[test]
    fn test_terminal_dragged_is_measured_from_the_bottom() {
        // The divider at y 600 in a 1000px window: 400px below it.
        assert_eq!(TerminalHeight::dragged(600.0, TALL).height, 400.0);
        // Stops at the terminal's minimum going down, the diff's going up.
        assert_eq!(
            TerminalHeight::dragged(TALL, TALL).height,
            layouts::TERMINAL_MIN_HEIGHT
        );
        assert_eq!(
            TerminalHeight::dragged(0.0, TALL).height,
            TerminalHeight { height: TALL }.fitted(TALL)
        );
    }

    #[test]
    fn test_drag_changes_is_relative_to_the_sidebar() {
        let widths = PanelWidths::default();
        // The changes panel starts after the sidebar and its divider.
        let x = widths.sidebar + 1.0 + 350.0;
        assert_eq!(widths.dragged(Divider::Changes, x, WIDE).changes, 350.0);
        assert_eq!(
            widths.dragged(Divider::Changes, 0.0, WIDE).changes,
            changes::min_width()
        );
    }
}
