//! A widget that turns mouse presses and drags over its content into selection
//! messages, for the diff's own text selection (see `diff::selection`). iced 0.14 can
//! select text only inside one `text_editor` or `text_input`, and the diff's code is
//! many texts (see `diff::ChunkWindow`), so the selection is worked out by the app from
//! where the mouse is.

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Point, Rectangle, Size, keyboard, window};

/// The left mouse button went down on the area.
#[derive(Debug, Clone, Copy)]
pub struct Press {
    /// Where, from the area's top-left corner.
    pub point: Point,
    /// A single, double or triple click.
    pub clicks: mouse::click::Kind,
    /// Shift was held: extend the selection there, rather than start a new one.
    pub extend: bool,
}

/// Where the mouse is while the button is held, from the area's top-left corner, even
/// outside the area, and how far it is above (negative) or below (positive) the visible
/// part, 0 inside it: what the app scrolls by.
#[derive(Debug, Clone, Copy)]
pub struct Drag {
    pub point: Point,
    pub overshoot: f32,
}

pub(super) struct SelectArea<'a, Message> {
    content: Element<'a, Message>,
    /// How much of the visible area's left side doesn't start a selection: the diff's
    /// sticky gutter, drawn over whatever is scrolled under it.
    skip_left: f32,
    on_press: Box<dyn Fn(Press) -> Message + 'a>,
    on_drag: Box<dyn Fn(Drag) -> Message + 'a>,
    on_release: Message,
}

/// `content`, whose presses (outside its visible area's leftmost `skip_left` pixels)
/// and drags come out as `on_press`, `on_drag` and `on_release`. The content is drawn
/// and laid out as it is; nothing in it gets fewer events.
pub(super) fn select_area<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    skip_left: f32,
    on_press: impl Fn(Press) -> Message + 'a,
    on_drag: impl Fn(Drag) -> Message + 'a,
    on_release: Message,
) -> Element<'a, Message> {
    Element::new(SelectArea {
        content: content.into(),
        skip_left,
        on_press: Box::new(on_press),
        on_drag: Box::new(on_drag),
        on_release,
    })
}

#[derive(Default)]
struct State {
    /// The button went down on the area and hasn't come up yet.
    dragging: bool,
    /// The last press, which tells a double or triple click.
    last_click: Option<mouse::Click>,
    /// Where the last press or drag message said the mouse was, so the same place isn't
    /// sent again.
    last_point: Option<Point>,
    modifiers: keyboard::Modifiers,
}

impl<'a, Message: Clone + 'a> SelectArea<'a, Message> {
    /// Ends a drag, if one is going on.
    fn release(&self, state: &mut State, shell: &mut Shell<'_, Message>) {
        if state.dragging {
            state.dragging = false;
            shell.publish(self.on_release.clone());
        }
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, iced::Theme, iced::Renderer>
    for SelectArea<'a, Message>
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let content = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(content.size(), vec![content])
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            content_layout(layout),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let from_corner = |position: Point| Point::ORIGIN + (position - bounds.position());

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            // Not captured: a focused text box elsewhere still sees the click outside
            // it, and lets go of the focus (and so of Ctrl+C).
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if !shell.is_event_captured() =>
            {
                let Some(position) = selectable(cursor, bounds, viewport, self.skip_left) else {
                    return;
                };
                let point = from_corner(position);
                let click = mouse::Click::new(point, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                state.last_point = Some(point);
                state.dragging = true;
                shell.publish((self.on_press)(Press {
                    point,
                    clicks: click.kind(),
                    extend: state.modifiers.shift(),
                }));
            }
            // A redraw too: scrolling (the wheel, or the app scrolling past an edge)
            // moves the content under a mouse that stays put.
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Window(window::Event::RedrawRequested(_))
                if state.dragging =>
            {
                // Outside the scrollable, or over its scrollbars, the cursor levitates:
                // it's still where it is.
                let Some(position) = cursor.land().position() else {
                    return;
                };
                let point = from_corner(position);
                if state.last_point == Some(point) {
                    return;
                }
                state.last_point = Some(point);
                let overshoot = if position.y < viewport.y {
                    position.y - viewport.y
                } else {
                    (position.y - (viewport.y + viewport.height)).max(0.0)
                };
                shell.publish((self.on_drag)(Drag { point, overshoot }));
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                self.release(state, shell);
            }
            // Released while another window had the mouse: it never comes back up here.
            Event::Window(window::Event::Unfocused) => self.release(state, shell),
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            content_layout(layout),
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let dragging = tree.state.downcast_ref::<State>().dragging;
        if dragging || selectable(cursor, layout.bounds(), viewport, self.skip_left).is_some() {
            return mouse::Interaction::Text;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            content_layout(layout),
            cursor,
            viewport,
            renderer,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            content_layout(layout),
            renderer,
            operation,
        );
    }
}

/// The content's layout, the area's only child.
fn content_layout(layout: Layout<'_>) -> Layout<'_> {
    layout.children().next().expect("the content's layout")
}

/// Where the cursor is, if it's over a part of the area that starts a selection: on
/// the area, in sight, and right of the skipped strip.
fn selectable(
    cursor: mouse::Cursor,
    bounds: Rectangle,
    viewport: &Rectangle,
    skip_left: f32,
) -> Option<Point> {
    let position = cursor.position_over(bounds)?;
    let in_sight = viewport.contains(position);
    (in_sight && position.x >= viewport.x + skip_left).then_some(position)
}
