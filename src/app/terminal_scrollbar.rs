//! The terminal's scrollbar, drawn like the app's others (`theme::thin_scrollbar` and
//! `theme::scrollbar`: no track, a thin rounded thumb that lightens under the mouse or
//! while dragged). iced_term has none, and the terminal isn't in a `scrollable`, so it's
//! a widget of its own, from the shell's `ScrollState`: dragging the thumb, or clicking
//! the track to jump there, asks for a scroll offset (`Message::TerminalScrolled`).
//! With no history to scroll back to (a new shell, or a full-screen program like `less`),
//! there's nothing to draw.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, renderer};
use iced::{Border, Color, Element, Event, Length, Rectangle, Size, Theme, mouse};
use iced_term::ScrollState;

use super::Message;
use crate::theme::Colors;

/// As wide as `theme::thin_scrollbar`'s thumb, with its margin around it.
const THUMB_WIDTH: f32 = 6.0;
const MARGIN: f32 = 2.0;
pub(super) const WIDTH: f32 = THUMB_WIDTH + 2.0 * MARGIN;
/// The shortest the thumb gets, so it stays easy to grab with a long history.
const MIN_THUMB: f32 = 20.0;

/// The scrollbar of the terminal with id `terminal`, at `state`, as tall as it's given.
pub(super) fn scrollbar<'a>(c: &Colors, terminal: u64, state: ScrollState) -> Element<'a, Message> {
    Element::new(Scrollbar {
        terminal,
        state,
        thumb: c.pill,
        thumb_active: c.scrollbar_hover,
    })
}

struct Scrollbar {
    terminal: u64,
    state: ScrollState,
    thumb: Color,
    thumb_active: Color,
}

/// Where the mouse grabbed the thumb, while it's dragged: that far below its top.
#[derive(Default)]
struct Drag {
    grabbed: Option<f32>,
    /// Whether the cursor was over the thumb when last checked, to redraw it when that
    /// changes.
    hovered: bool,
}

impl Scrollbar {
    /// The thumb in `bounds`, or `None` with nothing to scroll.
    fn thumb(&self, bounds: Rectangle) -> Option<Rectangle> {
        let (top, height) =
            thumb_span(bounds.y + MARGIN, bounds.height - 2.0 * MARGIN, self.state)?;
        Some(Rectangle {
            x: bounds.x + MARGIN,
            y: top,
            width: THUMB_WIDTH,
            height,
        })
    }

    /// Asks for the offset that puts the thumb's top at `top`, if it isn't there yet.
    fn scroll_to(&self, bounds: Rectangle, top: f32, shell: &mut Shell<'_, Message>) {
        let offset = offset_at(
            bounds.y + MARGIN,
            bounds.height - 2.0 * MARGIN,
            self.state,
            top,
        );
        if offset != self.state.offset {
            shell.publish(Message::TerminalScrolled(self.terminal, offset));
        }
    }
}

impl Widget<Message, Theme, iced::Renderer> for Scrollbar {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Drag>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Drag::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(WIDTH), Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(WIDTH, Length::Fill, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let drag = tree.state.downcast_mut::<Drag>();
        let bounds = layout.bounds();
        let Some(thumb) = self.thumb(bounds) else {
            drag.grabbed = None;
            return;
        };

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(position) = cursor.position_over(bounds) else {
                    return;
                };
                let grabbed = if thumb.contains(position) {
                    position.y - thumb.y
                } else {
                    // On the track: the thumb jumps there, centered on the cursor, and
                    // carries on as if grabbed in its middle, as in VS Code.
                    let grabbed = thumb.height / 2.0;
                    self.scroll_to(bounds, position.y - grabbed, shell);
                    grabbed
                };
                drag.grabbed = Some(grabbed);
                // The terminal widget drops its focus on any press outside itself, this
                // one too: it's given back, so typing still goes to the shell.
                shell.publish(Message::FocusTerminal(self.terminal));
                shell.capture_event();
                shell.request_redraw();
            }
            // Followed outside the bar too: the cursor soon runs ahead of a 10px strip.
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(grabbed) = drag.grabbed {
                    self.scroll_to(bounds, position.y - grabbed, shell);
                    shell.capture_event();
                }
                let hovered = cursor.is_over(thumb);
                if hovered != drag.hovered {
                    drag.hovered = hovered;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if drag.grabbed.is_some() =>
            {
                drag.grabbed = None;
                shell.capture_event();
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        let Some(thumb) = self.thumb(layout.bounds()) else {
            return;
        };
        let drag = tree.state.downcast_ref::<Drag>();
        let active = drag.grabbed.is_some() || cursor.is_over(thumb);
        renderer.fill_quad(
            renderer::Quad {
                bounds: thumb,
                border: Border {
                    radius: (THUMB_WIDTH / 2.0).into(),
                    ..Border::default()
                },
                ..renderer::Quad::default()
            },
            if active {
                self.thumb_active
            } else {
                self.thumb
            },
        );
    }
}

/// The thumb's top and height on a track from `top`, `height` tall, for `state`: as
/// tall as the share of the lines the screen shows, at the bottom when scrolled to the
/// bottom (offset 0). `None` with no history to scroll back to.
fn thumb_span(top: f32, height: f32, state: ScrollState) -> Option<(f32, f32)> {
    if state.history == 0 || height <= 0.0 {
        return None;
    }
    let total = (state.history + state.screen) as f32;
    let thumb = (height * state.screen as f32 / total)
        .max(MIN_THUMB)
        .min(height);
    // How far down the thumb is, from 0 at the top of the history to 1 at the bottom.
    let down = 1.0 - state.offset.min(state.history) as f32 / state.history as f32;
    Some((top + (height - thumb) * down, thumb))
}

/// The offset that puts the thumb's top at `thumb_top` on that track (the inverse of
/// `thumb_span`), clamped to the history, in whole lines.
fn offset_at(top: f32, height: f32, state: ScrollState, thumb_top: f32) -> usize {
    let Some((_, thumb)) = thumb_span(top, height, state) else {
        return 0;
    };
    let room = height - thumb;
    if room <= 0.0 {
        return state.offset;
    }
    let down = ((thumb_top - top) / room).clamp(0.0, 1.0);
    ((1.0 - down) * state.history as f32).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(offset: usize, history: usize, screen: usize) -> ScrollState {
        ScrollState {
            offset,
            history,
            screen,
        }
    }

    #[test]
    fn test_no_history_no_thumb() {
        assert_eq!(thumb_span(0.0, 200.0, state(0, 0, 20)), None);
    }

    #[test]
    fn test_thumb_is_the_screens_share_at_its_place() {
        // 20 lines shown out of 100: a fifth of the track.
        let (y, h) = thumb_span(0.0, 200.0, state(0, 80, 20)).unwrap();
        assert_eq!(h, 40.0);
        // At the bottom when not scrolled back, at the top when scrolled all the way.
        assert_eq!(y, 160.0);
        assert_eq!(thumb_span(0.0, 200.0, state(80, 80, 20)).unwrap().0, 0.0);
        // Halfway back, halfway up.
        assert_eq!(thumb_span(0.0, 200.0, state(40, 80, 20)).unwrap().0, 80.0);
    }

    #[test]
    fn test_long_history_keeps_a_grabbable_thumb() {
        let (_, h) = thumb_span(0.0, 200.0, state(0, 100_000, 20)).unwrap();
        assert_eq!(h, MIN_THUMB);
    }

    #[test]
    fn test_offset_at_undoes_thumb_span() {
        let at = state(30, 80, 20);
        let (y, _) = thumb_span(10.0, 200.0, at).unwrap();
        assert_eq!(offset_at(10.0, 200.0, at, y), 30);
        // Dragged past either end: clamped to the history.
        assert_eq!(offset_at(10.0, 200.0, at, -500.0), 80);
        assert_eq!(offset_at(10.0, 200.0, at, 500.0), 0);
    }
}
