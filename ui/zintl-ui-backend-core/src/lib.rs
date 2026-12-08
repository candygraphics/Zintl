//! Platform-neutral render nodes and the storage shared by native backends.
//!
//! Views render [`RenderNode`] descriptions; each backend maps them to its
//! platform's views and reports [`Event`]s back.

mod accessibility;
mod canvas;
mod clipboard;
mod context;
mod event;
mod model;
mod settings;
mod signal;
#[cfg(feature = "wgpu")]
mod wgpu_canvas;
mod window;

pub mod headless;
pub mod layout;
pub mod tree;

pub use accessibility::{
    Accessibility, AccessibilityRole, Announcement, AnnouncementPriority, Announcements,
};
pub use canvas::{
    Canvas2DHandler, CanvasEvent, CanvasEventContext, CanvasHost, CanvasId, CanvasNode,
    CanvasSetup, Cursor, Frame, GesturePhase, Invalidator, Key, KeyEvent, KeyPhase, MagnifyEvent,
    Modifiers, NamedKey, Palette, PaletteColor, PointerButton, PointerEvent, PointerPhase, Redraw,
    RedrawPolicy, ScrollEvent,
};
pub use clipboard::{Clipboard, ClipboardAccess, MemoryClipboard};
pub use context::{Context, StoreSender, StoreUpdate, StoreUpdates};
pub use event::{Event, EventKind};
pub use headless::HeadlessBackend;
pub use model::{
    AlertButton, AlertButtonRole, AlertConfig, AlertStyle, BezelStyle, ButtonType, CalendarDate,
    CommandItem, CommandMenu, CommandModifier, CommandRole, CommandSet, DatePickerStyle,
    FieldAccessory, FileDialogConfig, FileDialogMode, ListSection, ListStyle, MenuRole,
    NumberFormat, PopoverEdge, ScrollAlignment, ScrollAxes, ScrollTarget, ShortcutKey, Sidebar,
    SidebarItem, SidebarSearch, SidebarSection, SortOrder, SystemColor, TableColumn, TextAlignment,
    TextColor, TextStyle, TitleBar, Toolbar, ToolbarItem, WindowAppMenu, WindowStyle,
};
pub use settings::{MemorySettings, Settings, SettingsAccess};
pub use signal::Signal;
#[cfg(feature = "wgpu")]
pub use wgpu;
#[cfg(feature = "wgpu")]
pub use wgpu_canvas::{WgpuCanvasHandler, WgpuContext, WgpuError, WgpuSetup, WgpuTarget};
pub use window::{WindowPlacement, WindowPosition};
pub use zintl_ui_graphics as graphics;
pub use zintl_ui_graphics::{Color, Point, Rect};
use zintl_ui_layout::{LayoutStyle, Size};

pub type MainTask = Box<dyn FnOnce() + Send + 'static>;

pub type MainTaskSender = dyn Fn(MainTask) -> bool + Send + Sync;

/// A push, toggle, checkbox, or radio button.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub title: String,
    pub button_type: ButtonType,
    /// `None` draws the button without a bezel.
    pub bezel: Option<BezelStyle>,
    pub on: bool,
    pub system_image: Option<String>,
    pub key_equivalent: Option<String>,
    pub destructive: bool,
    /// A click shows the button's context menu below it instead of activating it.
    pub shows_menu: bool,
    /// Clicks leave `on` as declared instead of toggling it, as for a selection.
    pub keeps_state: bool,
    /// The title's color; `None` uses the platform's.
    pub title_color: Option<Color>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewKind {
    Container,
    Button(Button),
    TextField {
        value: String,
        placeholder: Option<String>,
        /// Read-only fields keep their text selectable but never report edits.
        editable: bool,
        selectable: bool,
        /// Fields without a border are labels, sized from their text.
        bordered: bool,
        draws_background: bool,
        multiline: bool,
        style: TextStyle,
        /// Each increase makes the field take keyboard focus.
        focus: u64,
        accessory: Option<FieldAccessory>,
    },
    /// A scrolling rich text editor that fills its parent.
    TextEditor {
        text: graphics::AttributedText,
        /// Each increase makes the editor take keyboard focus.
        focus: u64,
    },
    Switch {
        on: bool,
    },
    Slider {
        value: f64,
        minimum: f64,
        maximum: f64,
        tick_marks: usize,
        snaps_to_ticks: bool,
    },
    PopUpButton {
        items: Vec<String>,
        selected: Option<usize>,
    },
    SegmentedControl {
        segments: Vec<String>,
        selected: Option<usize>,
    },
    ComboBox {
        items: Vec<String>,
        value: String,
        placeholder: Option<String>,
    },
    NumberField {
        value: f64,
        format: NumberFormat,
        /// Text shown instead of the formatted value; edits then arrive as
        /// [`Event::TextChanged`] while the user types and
        /// [`Event::TextCommitted`] when editing ends, for the view to parse.
        text: Option<String>,
        /// Text shown while the field is empty.
        placeholder: Option<String>,
        /// Read-only fields hide the stepper and never report edits; their text stays selectable.
        editable: bool,
        /// Each increase makes the field take keyboard focus.
        focus: u64,
        accessory: Option<FieldAccessory>,
    },
    SearchField {
        value: String,
        placeholder: Option<String>,
    },
    /// A calendar date in a text field or a month calendar.
    DatePicker {
        date: CalendarDate,
        style: DatePickerStyle,
    },
    ColorWell {
        color: Color,
    },
    /// Spins while `value` is `None`; otherwise shows `value` in `0.0..=1.0` as a bar.
    ProgressIndicator {
        value: Option<f64>,
    },
    /// A thin line; its layout decides whether it runs across or down.
    Separator,
    /// Children are laid out in the scrollable document view.
    ScrollView {
        axes: ScrollAxes,
        /// The `(x, y)` document point restored at the top-left once the view is created.
        offset: Option<(f64, f64)>,
        /// Scrolls to this descendant whenever it changes.
        reveal: Option<ScrollTarget>,
    },
    /// Each child is the page for the title at the same index.
    TabView {
        titles: Vec<String>,
        selected: usize,
    },
    /// A selectable list; each child is the row for the ID at the same position.
    List {
        sections: Vec<ListSection>,
        selected: Option<String>,
        style: ListStyle,
    },
    /// A table with column headers; the children are the cells, row by row.
    Table {
        columns: Vec<TableColumn>,
        /// Row IDs; each row has one cell per column.
        rows: Vec<String>,
        selected: Option<String>,
        /// Whether the table always shows `selected`, so a selection the app rejects is undone.
        follows_selection: bool,
        /// The order the header shows; the app sorts `rows` itself.
        sort: Option<SortOrder>,
        /// Whether columns wider than the table shrink to fit its width.
        fit_columns: bool,
        striped: bool,
        /// Whether the last children, one per column, form a row that stays below the rows.
        ///
        /// It cannot be selected and is not part of `rows`, so sorting leaves it in place.
        summary: bool,
    },
    /// A view drawn by its canvas handler.
    Canvas2D {
        canvas: CanvasNode,
        redraw: RedrawPolicy,
        /// Whether a click or the handler can give the canvas keyboard focus.
        focusable: bool,
        /// Whether input is reported as [`Event::Canvas`] after the handler saw it.
        reports_input: bool,
    },
    /// A view rendered by its wgpu canvas handler.
    #[cfg(feature = "wgpu")]
    WgpuCanvas {
        canvas: CanvasNode,
        redraw: RedrawPolicy,
        /// Whether a click or the handler can give the canvas keyboard focus.
        focusable: bool,
        /// Whether input is reported as [`Event::Canvas`] after the handler saw it.
        reports_input: bool,
    },
}

impl ViewKind {
    /// Returns whether a view that rendered `old`, or is new, should now take keyboard focus.
    ///
    /// Text, number fields, and editors take focus each time their focus request count increases.
    pub fn requests_focus(old: Option<&Self>, new: &Self) -> bool {
        let focus = |kind: &Self| match kind {
            Self::TextField { focus, .. }
            | Self::TextEditor { focus, .. }
            | Self::NumberField { focus, .. } => *focus,
            _ => 0,
        };
        focus(new) > old.map_or(0, focus)
    }

    /// Returns whether this control shows its rendered value again after the user changes it.
    ///
    /// Discrete controls follow the app's value, so a change the app rejects
    /// is undone. Text inputs keep what the user is entering.
    pub fn reverts_user_changes(&self) -> bool {
        match self {
            Self::Button(button) => button.button_type != ButtonType::MomentaryPushIn,
            Self::Switch { .. }
            | Self::Slider { .. }
            | Self::PopUpButton { .. }
            | Self::SegmentedControl { .. }
            | Self::TabView { .. }
            | Self::ColorWell { .. }
            | Self::DatePicker { .. } => true,
            Self::Table {
                follows_selection, ..
            } => *follows_selection,
            _ => false,
        }
    }

    /// Returns the handler of a canvas view of any kind.
    pub fn canvas(&self) -> Option<&CanvasNode> {
        match self {
            Self::Canvas2D { canvas, .. } => Some(canvas),
            #[cfg(feature = "wgpu")]
            Self::WgpuCanvas { canvas, .. } => Some(canvas),
            _ => None,
        }
    }

    fn canvas_mut(&mut self) -> Option<&mut CanvasNode> {
        match self {
            Self::Canvas2D { canvas, .. } => Some(canvas),
            #[cfg(feature = "wgpu")]
            Self::WgpuCanvas { canvas, .. } => Some(canvas),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
/// A view, window, presentation, or menu that a backend renders natively.
pub enum RenderNode {
    Window {
        sidebar: Option<Sidebar>,
        /// The size of the content area, below the title bar.
        size: Size,
        /// The top-left corner of the frame in screen points, top-left origin;
        /// `None` centers a new window on the screen.
        position: Option<Point>,
        title: String,
        title_bar: TitleBar,
        id: Option<String>,
        style: WindowStyle,
        toolbar: Option<Toolbar>,
        /// Saves the frame under this name and restores it on the next launch.
        autosave: Option<String>,
        document: DocumentState,
    },
    View {
        kind: ViewKind,
        layout: LayoutStyle,
        id: Option<String>,
        enabled: bool,
        /// Receives mouse input inside the title bar area of a window whose
        /// content extends under it; other views leave that area to the window.
        title_bar_interactive: bool,
        /// Text shown when the pointer rests on the view, such as why it is disabled.
        help: Option<String>,
        /// What assistive apps such as VoiceOver report for the view.
        accessibility: Accessibility,
    },
    /// A contextual menu for the parent view.
    ContextMenu { items: Vec<CommandItem> },
    /// A popover anchored to the parent view; children are its content.
    Popover {
        presented: bool,
        edge: PopoverEdge,
        /// `None` sizes the popover to fit its content.
        size: Option<Size>,
    },
    /// An alert sheet on the containing window.
    Alert {
        presented: bool,
        config: AlertConfig,
    },
    /// An open or save panel sheet on the containing window.
    FileDialog {
        presented: bool,
        config: FileDialogConfig,
    },
    /// The shared color panel, connected to the containing window.
    ColorPanel {
        presented: bool,
        color: Color,
        shows_alpha: bool,
    },
    /// The application's main menu; it must be a root-level node.
    MainMenu(CommandSet),
}

impl RenderNode {
    /// Returns whether this node is presented outside its parent's layout.
    pub fn is_attachment(&self) -> bool {
        matches!(
            self,
            Self::ContextMenu { .. }
                | Self::Popover { .. }
                | Self::Alert { .. }
                | Self::FileDialog { .. }
                | Self::ColorPanel { .. }
        )
    }

    /// Keeps the canvas handler of `mounted` and reconciles this node's handler into it.
    ///
    /// Backends call this before storing an updated node so the native view
    /// keeps drawing with the handler that owns its state.
    pub fn adopt_canvas(&mut self, mounted: &RenderNode) {
        if let (Self::View { kind, .. }, Self::View { kind: old, .. }) = (self, mounted)
            && std::mem::discriminant(kind) == std::mem::discriminant(old)
            && let (Some(canvas), Some(mounted)) = (kind.canvas_mut(), old.canvas())
            && canvas.handler_type() == mounted.handler_type()
        {
            mounted.adopt(canvas);
            *canvas = mounted.clone();
        }
    }
}

impl zintl_ui::renderer::RenderNode for RenderNode {
    type Event = Event;
    type Context<'a> = Context<'a>;

    /// Views keep their native object while only properties change.
    fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::View { kind: first, .. }, Self::View { kind: second, .. }) => {
                std::mem::discriminant(first) == std::mem::discriminant(second)
                    && match (first.canvas(), second.canvas()) {
                        (Some(first), Some(second)) => {
                            first.handler_type() == second.handler_type()
                        }
                        _ => true,
                    }
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

/// How a window treats unsaved changes, closing, and Undo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentState {
    /// Shows the unsaved-changes mark in the close button.
    pub edited: bool,
    /// Closing and quitting report [`Event::WindowCloseRequested`] instead of closing.
    pub confirms_close: bool,
    /// Each increase closes the window without asking again.
    pub close_requests: u64,
    /// The app's undo history; `None` leaves Undo to text editing alone.
    pub undo: Option<UndoState>,
}

/// Whether the app's undo history can step back and forward.
///
/// While it is set and no text view is editing, Undo and Redo report
/// [`Event::Undo`] and [`Event::Redo`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UndoState {
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(usize);
