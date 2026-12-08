//! Two panes separated by a draggable divider.

use std::ops::RangeInclusive;
use std::rc::Rc;

use zintl_ui::element::{ElementFactory, IntoElement};
use zintl_ui::store::{Local, Store};
use zintl_ui::view::View;
use zintl_ui_layout::{Axis, CrossAxisAlignment, Size};

use crate::graphics::{self, Graphics2D};
use crate::modifiers;
use crate::{
    Canvas2D, Canvas2DHandler, CanvasEvent, CanvasEventContext, Color, Context, Cursor, Element,
    Frame, HStack, Layout, NativeView, PaletteColor, PointerButton, PointerPhase, Redraw,
    RenderNode, VStack, ViewModifiers, list,
};

/// Two panes with a divider that the user drags to resize the first one.
///
/// The second pane takes the remaining space. Nest split views for more panes.
#[derive(Clone)]
pub struct SplitView {
    axis: Axis,
    first: ElementFactory<RenderNode>,
    second: ElementFactory<RenderNode>,
    range: RangeInclusive<f32>,
    position: Local<f32>,
    autosave: Option<String>,
    on_resize_end: Option<Rc<ResizeEnd>>,
    /// Whether a saved position was applied, so a remount does not apply it again.
    restored: Store<bool>,
    modifiers: ViewModifiers,
}

/// Runs with the first pane's size when the user finishes dragging the divider.
type ResizeEnd = dyn for<'a> Fn(&mut Context<'a>, f32);

impl SplitView {
    /// Thickness of the divider's hit area in points.
    const DIVIDER: f32 = 6.0;

    /// Places the panes side by side.
    pub fn horizontal<A, B>(first: A, second: B) -> Self
    where
        A: Clone + IntoElement<Output = RenderNode> + 'static,
        B: Clone + IntoElement<Output = RenderNode> + 'static,
    {
        Self::new(Axis::Horizontal, first, second)
    }

    /// Places the first pane above the second.
    pub fn vertical<A, B>(first: A, second: B) -> Self
    where
        A: Clone + IntoElement<Output = RenderNode> + 'static,
        B: Clone + IntoElement<Output = RenderNode> + 'static,
    {
        Self::new(Axis::Vertical, first, second)
    }

    fn new<A, B>(axis: Axis, first: A, second: B) -> Self
    where
        A: Clone + IntoElement<Output = RenderNode> + 'static,
        B: Clone + IntoElement<Output = RenderNode> + 'static,
    {
        Self {
            axis,
            first: ElementFactory::new(first),
            second: ElementFactory::new(second),
            range: 0.0..=f32::INFINITY,
            position: Local::new(240.0),
            autosave: None,
            on_resize_end: None,
            restored: Store::default(),
            modifiers: ViewModifiers::default(),
        }
    }

    /// Sets the first pane's starting size along the axis.
    ///
    /// A position saved with [`SplitView::autosave`] takes precedence.
    pub fn position(mut self, size: f32) -> Self {
        self.position.set_initial(size);
        self
    }

    /// Limits the first pane's size.
    ///
    /// It applies whatever sets the size: dragging, [`SplitView::position`], a
    /// saved position, or the value of a bound Store. A bound Store keeps a
    /// value outside the range; the pane is drawn at the nearest end.
    pub fn range(mut self, range: RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }

    /// Reads and writes the first pane's size through `store`, for example to keep it.
    pub fn bind(mut self, store: Store<f32>) -> Self {
        self.position.bind(store);
        self
    }

    /// Saves the divider position under `name` and restores it when the split view is created again.
    ///
    /// The position is saved each time the user finishes dragging the
    /// divider, where [`Window::autosave`](crate::Window::autosave) keeps
    /// window frames. A saved position replaces [`SplitView::position`] and,
    /// when the split view first appears, the value of a bound Store.
    pub fn autosave(mut self, name: impl Into<String>) -> Self {
        self.autosave = Some(name.into());
        self
    }

    /// Runs `action` with the first pane's size each time the user finishes dragging the divider.
    ///
    /// Unlike the bound Store, which changes on every pointer movement, it
    /// runs once per drag, for example to save the size.
    pub fn on_resize_end(
        mut self,
        action: impl for<'a> Fn(&mut Context<'a>, f32) + 'static,
    ) -> Self {
        self.on_resize_end = Some(Rc::new(action));
        self
    }

    /// Returns the settings name a position saved under `name` is kept at.
    fn settings_name(name: &str) -> String {
        format!("zintl.split-view.{name}")
    }

    /// Wraps a pane's content.
    ///
    /// Panes may be smaller than their content, which is clipped, so wide
    /// content does not push the divider or the other pane aside.
    fn pane(content: &ElementFactory<RenderNode>) -> VStack {
        VStack::new(vec![content.clone()]).minimum_size(Size::new(0.0, 0.0))
    }

    /// Returns `size` limited to `range` and never negative.
    fn clamp(range: &RangeInclusive<f32>, size: f32) -> f32 {
        size.clamp(*range.start(), *range.end()).max(0.0)
    }
}

impl View for SplitView {
    type Output = RenderNode;

    fn init(&mut self, cx: &mut Context<'_>) {
        let saved = self
            .autosave
            .as_deref()
            .and_then(|name| cx.settings().number(&Self::settings_name(name)))
            .filter(|size| size.is_finite())
            .map(|size| size as f32);
        let initial = Self::clamp(&self.range, saved.unwrap_or(*self.position.initial()));
        self.position.set_initial(initial);
        self.position.init(cx);
        self.restored = cx.store(false);
        // A bound Store ignores the initial value, so the saved one is written
        // to it, once, as the split view first appears.
        if saved.is_some() && !*cx.get(self.restored) {
            cx.update(self.position.store(), |size| *size = initial);
            cx.update(self.restored, |restored| *restored = true);
        }
    }

    fn render(&self, cx: &mut Context<'_>) -> impl IntoElement<Output = RenderNode> {
        self.native_element(cx)
    }
}

impl NativeView for SplitView {
    modifiers!();

    fn base_element(&self, cx: &mut Context<'_>) -> Element<RenderNode> {
        let position = self.position.store();
        let size = Self::clamp(&self.range, *cx.get(position));
        let range = self.range.clone();
        let autosave = self.autosave.as_deref().map(Self::settings_name);
        let on_resize_end = self.on_resize_end.clone();
        let divider =
            Canvas2D::new(Divider::new(self.axis)).on_action(move |cx, drag: &DividerDrag| {
                match *drag {
                    // The pane is drawn at the clamped size, so a drag starts from there.
                    DividerDrag::Moved { delta } => cx.update(position, |size| {
                        *size = Self::clamp(&range, Self::clamp(&range, *size) + delta as f32);
                    }),
                    DividerDrag::Ended => {
                        let size = Self::clamp(&range, *cx.get(position));
                        if let Some(name) = &autosave {
                            cx.settings().set_number(name, f64::from(size));
                        }
                        if let Some(action) = &on_resize_end {
                            action(cx, size);
                        }
                    }
                }
            });
        match self.axis {
            Axis::Horizontal => HStack::new(list![
                Self::pane(&self.first).width(size),
                divider.minimum_size(Size::new(Self::DIVIDER, 0.0)),
                Self::pane(&self.second).grow(),
            ])
            .spacing(0.0)
            // Panes and the divider take the split view's full height.
            .alignment(CrossAxisAlignment::Stretch)
            .fill_width()
            .grow()
            .native_element(cx),
            Axis::Vertical => VStack::new(list![
                Self::pane(&self.first).height(size),
                divider.minimum_size(Size::new(0.0, Self::DIVIDER)),
                Self::pane(&self.second).grow(),
            ])
            .spacing(0.0)
            .fill_width()
            .grow()
            .native_element(cx),
        }
    }
}

/// A drag of the divider along its split view's axis.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DividerDrag {
    /// The pointer moved `delta` canvas points from where it pressed the divider.
    Moved { delta: f64 },
    /// The pointer was released after moving the divider.
    Ended,
}

/// Draws the divider line, follows drags, and keeps them from reaching views behind it.
#[derive(Clone)]
struct Divider {
    axis: Axis,
    /// Where the pointer pressed the divider, along the axis; set while dragging.
    ///
    /// The mounted handler keeps it across renders, so a drag survives the
    /// split view being rebuilt.
    grab: Option<f64>,
    /// Whether the divider moved since the pointer pressed it.
    moved: bool,
}

impl Divider {
    fn new(axis: Axis) -> Self {
        Self {
            axis,
            grab: None,
            moved: false,
        }
    }
}

impl Canvas2DHandler for Divider {
    fn draw(&mut self, g: &mut Graphics2D<'_>, frame: &Frame) {
        let line = match self.axis {
            Axis::Horizontal => {
                graphics::Rect::new((frame.width() / 2.0).floor(), 0.0, 1.0, frame.height())
            }
            Axis::Vertical => {
                graphics::Rect::new(0.0, (frame.height() / 2.0).floor(), frame.width(), 1.0)
            }
        };
        g.clear(Color::TRANSPARENT);
        g.fill_rect(line, frame.palette.resolve(PaletteColor::Separator));
    }

    // The divider follows the pointer, so the pointer stays at the grab point
    // and each move reports its distance from there. Consuming the drag keeps
    // the window from moving when the divider sits under a transparent title bar.
    fn event(&mut self, event: &CanvasEvent, cx: &mut CanvasEventContext) -> bool {
        let CanvasEvent::Pointer(pointer) = event else {
            return false;
        };
        let along = match self.axis {
            Axis::Horizontal => pointer.location.x,
            Axis::Vertical => pointer.location.y,
        };
        match (pointer.phase, pointer.button) {
            (PointerPhase::Entered, _) => cx.set_cursor(match self.axis {
                Axis::Horizontal => Cursor::ResizeLeftRight,
                Axis::Vertical => Cursor::ResizeUpDown,
            }),
            (PointerPhase::Down, Some(PointerButton::Primary)) => {
                self.grab = Some(along);
                self.moved = false;
            }
            (PointerPhase::Moved, Some(PointerButton::Primary)) => {
                if let Some(grab) = self.grab {
                    self.moved = true;
                    cx.emit(DividerDrag::Moved {
                        delta: along - grab,
                    });
                }
            }
            (PointerPhase::Up, _) => {
                if self.grab.take().is_some() && std::mem::take(&mut self.moved) {
                    cx.emit(DividerDrag::Ended);
                }
            }
            _ => {}
        }
        matches!(
            pointer.phase,
            PointerPhase::Down | PointerPhase::Moved | PointerPhase::Up
        ) && pointer.button.is_some()
    }

    fn reconcile(&mut self, next: Self) -> Redraw {
        // Keep the grab point of a drag in progress.
        let redraw = if self.axis == next.axis {
            Redraw::No
        } else {
            Redraw::Yes
        };
        self.axis = next.axis;
        redraw
    }
}
