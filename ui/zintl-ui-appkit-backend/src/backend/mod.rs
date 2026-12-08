use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use messageloop_appkit::{Context as MessageContext, MessageLoopError, Sender};
use zintl_ui::event::EventRouteId;
use zintl_ui::renderer::RenderBackend;
use zintl_ui::view::StoreContext;
use zintl_ui_layout::{LayoutError, Size};
use zpd_appkit::actor::{ActorId, EventRouteToken};
use zpd_appkit::runloop::{Application, ApplicationError};
use zpd_appkit::ui::{
    AccessibilityNotification, AlertSheet, ColorPanelSession, ContextMenu, FileDialogSheet,
    ListEntry, Popover, UiError, ViewRef,
};

mod app;
mod attachment;
mod canvas;
mod clipboard;
mod layout;
mod native;
mod settings;
#[cfg(feature = "wgpu")]
mod wgpu;

use app::Message;
pub use app::run_composer;
use attachment::Attachment;
use clipboard::SystemClipboard;
use native::NativeNode;
use settings::SystemSettings;

use crate::convert::{Native, Shared};

use super::{
    Accessibility, Color, CommandSet, Context, MainTask, NodeId, Point, RenderNode, Sidebar,
    TextAlignment, TitleBar, Toolbar, ViewKind, WindowPlacement, WindowPosition, WindowStyle,
};
use zintl_ui_backend_core::layout::{HostLayout, LayoutSnapshot};
use zintl_ui_backend_core::tree::{ErrorSlot, MainTasks, NodeTree};

/// Inset between a popover's edge and its content.
const POPOVER_PADDING: f32 = 12.0;

#[derive(Debug)]
pub enum AppError {
    Application(ApplicationError),
    Ui(UiError),
    Layout(LayoutError),
    MessageLoop(MessageLoopError),
    /// A wgpu canvas could not reach the GPU; it stays blank.
    #[cfg(feature = "wgpu")]
    Wgpu(crate::WgpuError),
    NoWindow,
    InvalidTree,
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Application(error) => error.fmt(formatter),
            Self::Ui(error) => error.fmt(formatter),
            Self::Layout(error) => error.fmt(formatter),
            Self::MessageLoop(error) => error.fmt(formatter),
            #[cfg(feature = "wgpu")]
            Self::Wgpu(error) => error.fmt(formatter),
            Self::NoWindow => formatter.write_str("the rendered tree does not contain a window"),
            Self::InvalidTree => formatter.write_str("a window cannot be nested in a view"),
        }
    }
}

impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Application(error) => Some(error),
            Self::Ui(error) => Some(error),
            Self::Layout(error) => Some(error),
            Self::MessageLoop(error) => Some(error),
            #[cfg(feature = "wgpu")]
            Self::Wgpu(error) => Some(error),
            Self::NoWindow | Self::InvalidTree => None,
        }
    }
}

impl From<UiError> for AppError {
    fn from(error: UiError) -> Self {
        Self::Ui(error)
    }
}

impl From<LayoutError> for AppError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

/// Native state of a rendered Window node.
struct WindowState {
    native: ActorId,
    layout: Rc<RefCell<HostLayout<NativeNode>>>,
    style: WindowStyle,
    /// The content size last applied; `None` until the window is placed once.
    applied_size: Option<Size>,
    /// The declared position last applied, so an unchanged one does not move the window back.
    applied_position: Option<Point>,
    applied_title_bar: Option<TitleBar>,
    /// `None` until the sidebar declaration has been applied once.
    applied_sidebar: Option<Option<Sidebar>>,
    /// `None` until the toolbar declaration has been applied once.
    applied_toolbar: Option<Option<Toolbar>>,
    /// The close request count already handled; a higher count closes the window.
    applied_close_requests: u64,
    /// Set when the user closed the window; it is not recreated afterwards.
    closed: bool,
}

/// AppKit state attached to a rendered node.
#[derive(Default)]
struct NodeState {
    native: Option<Rc<NativeNode>>,
    window: Option<WindowState>,
    attachment: Option<Attachment>,
    /// The attachment declaration last applied to `attachment`.
    applied: Option<RenderNode>,
}

impl NodeState {
    fn is_closed_window(&self) -> bool {
        self.window.as_ref().is_some_and(|state| state.closed)
    }
}

/// GPU objects every wgpu canvas of the app shares.
///
/// The app owns them instead of a thread-local, so they are released while the
/// app exits; Metal cleanup fails once thread-locals are being destroyed.
#[derive(Clone, Default)]
pub(super) struct GpuSlot {
    #[cfg(feature = "wgpu")]
    context: Rc<RefCell<Option<crate::WgpuContext>>>,
}

impl GpuSlot {
    /// Drops the app's reference; canvases that are still mounted keep theirs.
    pub(super) fn release(&self) {
        #[cfg(feature = "wgpu")]
        drop(self.context.borrow_mut().take());
    }
}

pub struct AppKitBackend {
    tree: NodeTree<NodeState>,
    retired_windows: Vec<ActorId>,
    structure_dirty: bool,
    layout_dirty: bool,
    pending_error: ErrorSlot<AppError>,
    main_tasks: MainTasks,
    main_menu: Option<CommandSet>,
    /// Installed while the tree declares no main menu.
    default_main_menu: Option<CommandSet>,
    opened_window: bool,
    gpu: GpuSlot,
    /// Set when an ID or `labeled_by` changed, so accessibility titles relink.
    titles_dirty: bool,
    /// Controls the user changed; their rendered values are shown again on the next synchronization.
    changed_by_user: Vec<NodeId>,
    /// Controls the user is typing in; number fields keep typed text until the next synchronization.
    typing: Vec<NodeId>,
    /// Views that take keyboard focus once they are shown in their window.
    pending_focus: Vec<NodeId>,
    /// Windows whose toolbar search field takes keyboard focus once they are synchronized.
    pending_search_focus: Vec<ActorId>,
}

impl Default for AppKitBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AppKitBackend {
    pub fn new() -> Self {
        Self {
            tree: NodeTree::new(),
            retired_windows: Vec::new(),
            structure_dirty: true,
            layout_dirty: true,
            pending_error: ErrorSlot::default(),
            main_tasks: MainTasks::new(),
            main_menu: None,
            default_main_menu: None,
            opened_window: false,
            gpu: GpuSlot::default(),
            titles_dirty: false,
            changed_by_user: Vec::new(),
            typing: Vec::new(),
            pending_focus: Vec::new(),
            pending_search_focus: Vec::new(),
        }
    }

    /// Sets the main menu installed while the tree declares none.
    pub fn set_default_main_menu(&mut self, commands: CommandSet) {
        self.default_main_menu = Some(commands);
    }

    fn set_main_task_sender(&mut self, sender: impl Fn(MainTask) -> bool + Send + Sync + 'static) {
        self.main_tasks.connect(sender);
    }

    pub fn value(&self, id: NodeId) -> Option<&RenderNode> {
        self.tree.value(id)
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.tree.children(id)
    }

    /// Returns the Composer route associated with a rendered backend node.
    pub fn event_route(&self, id: NodeId) -> Option<EventRouteId> {
        self.tree.node(id).event_route
    }

    fn state(&self, id: NodeId) -> &NodeState {
        &self.tree.node(id).state
    }

    fn state_mut(&mut self, id: NodeId) -> &mut NodeState {
        &mut self.tree.node_mut(id).state
    }

    fn kind(&self, id: NodeId) -> RenderNode {
        self.tree.kind(id)
    }

    /// Records the first error, ignoring natives that AppKit already closed.
    fn record_error(&mut self, error: AppError) {
        if !matches!(error, AppError::Ui(UiError::Closed)) {
            self.pending_error.record(error);
        }
    }

    fn remove_subtree(&mut self, id: NodeId) {
        let mut retired = Vec::new();
        let mut errors = Vec::new();
        self.tree.remove_subtree(id, &mut |node| {
            if let Some(window) = &node.state.window {
                retired.push(window.native);
            }
            if let Some(native) = node.state.native
                && let Err(error) = native.as_view().remove_from_superview()
            {
                errors.push(error);
            }
        });
        self.retired_windows.extend(retired);
        for error in errors {
            self.record_error(AppError::Ui(error));
        }
    }

    /// Drops native state below a window whose native object was replaced.
    fn reset_natives(&mut self, id: NodeId) {
        *self.state_mut(id) = NodeState::default();
        for child in self.children(id).to_vec() {
            self.reset_natives(child);
        }
    }

    /// Returns whether the app should end because its last normal window is gone.
    fn should_terminate(&self) -> bool {
        self.opened_window && !self.tree.has_normal_window(NodeState::is_closed_window)
    }

    fn mark_window_closed(&mut self, native: ActorId) {
        for state in self.tree.states_mut() {
            if let Some(window) = &mut state.window
                && window.native == native
            {
                window.closed = true;
            }
        }
    }

    fn main_menu_route(&self) -> Option<EventRouteId> {
        self.tree.main_menu_route()
    }

    /// Records that the user changed the control `route` belongs to, before its handlers run.
    fn note_user_change(&mut self, route: EventRouteId) {
        if let Some(id) = self.tree.find_route(route) {
            self.changed_by_user.push(id);
        }
    }

    /// Records that the user is typing in the control `route` belongs to, before its handlers run.
    ///
    /// The value the view parses from that text then does not replace it.
    fn note_typing(&mut self, route: EventRouteId) {
        if let Some(id) = self.tree.find_route(route)
            && let Some(native) = &self.state(id).native
        {
            native.hold_text(true);
            self.typing.push(id);
        }
    }

    /// Shows the rendered value again in controls the user changed.
    fn revert_user_changes(&self) -> Result<(), AppError> {
        for id in self.tree.user_change_targets(&self.changed_by_user) {
            if let (Some(native), Some(RenderNode::View { kind, .. })) =
                (self.state(id).native.as_ref(), self.value(id))
            {
                native.apply(Some(kind), kind)?;
            }
        }
        Ok(())
    }

    fn synchronize(
        &mut self,
        application: &Application,
        cx: &MessageContext<'_, '_, Message>,
    ) -> Result<(), AppError> {
        self.pending_error.take()?;
        let reverted = self.revert_user_changes();
        self.changed_by_user.clear();
        for id in std::mem::take(&mut self.typing) {
            if self.tree.contains(id)
                && let Some(native) = &self.state(id).native
            {
                native.hold_text(false);
            }
        }
        reverted?;
        for window in self.retired_windows.drain(..) {
            cx.remove_window(window);
        }
        self.synchronize_main_menu(application, cx)?;
        let window_ids = self.tree.window_ids(NodeState::is_closed_window);
        if window_ids.is_empty() && !self.opened_window {
            return Err(AppError::NoWindow);
        }
        let rebuild_structure = self.structure_dirty;
        for window_id in window_ids {
            self.synchronize_window(application, cx, window_id, rebuild_structure)?;
        }
        self.structure_dirty = false;
        self.layout_dirty = false;
        self.titles_dirty = false;
        // Views are attached and laid out now, so new views can take focus too.
        for id in std::mem::take(&mut self.pending_focus) {
            if self.tree.contains(id)
                && let Some(native) = &self.state(id).native
            {
                native.focus()?;
            }
        }
        for window in std::mem::take(&mut self.pending_search_focus) {
            if cx.contains_window(window) {
                cx.with_window(window, |window| window.focus_toolbar_search())
                    .ok_or(UiError::Closed)??;
            }
        }
        self.pending_error.take()
    }

    fn synchronize_main_menu(
        &mut self,
        application: &Application,
        cx: &MessageContext<'_, '_, Message>,
    ) -> Result<(), AppError> {
        let commands = self.tree.main_menu(self.default_main_menu.as_ref());
        if self.main_menu.as_ref() != Some(&commands) {
            let sender = cx.sender();
            application.set_commands(&commands.native(), move |id| {
                let _ = sender.send(Message::Command(id.into()));
            })?;
            self.main_menu = Some(commands);
        }
        Ok(())
    }

    fn synchronize_window(
        &mut self,
        application: &Application,
        cx: &MessageContext<'_, '_, Message>,
        window_id: NodeId,
        rebuild_structure: bool,
    ) -> Result<(), AppError> {
        let RenderNode::Window {
            size,
            position,
            title,
            title_bar,
            id,
            sidebar,
            style,
            toolbar,
            autosave,
            document,
        } = self.kind(window_id)
        else {
            return Ok(());
        };

        // The native class cannot change, so a new style needs a new window.
        if let Some(state) = &self.state(window_id).window
            && state.style != style
        {
            cx.remove_window(state.native);
            self.reset_natives(window_id);
        }
        let new_window = self
            .state(window_id)
            .window
            .as_ref()
            .is_none_or(|state| !cx.contains_window(state.native));
        if new_window {
            let route = self.event_route(window_id).map(route_token);
            let native = cx.create_styled_window(route, style.native())?;
            let layout = Rc::new(RefCell::new(HostLayout::default()));
            let callback_layout = layout.clone();
            let callback_error = self.pending_error.clone();
            cx.with_window(native, |window| {
                window.set_content_layout_handler(move |bounds, title_bar_inset| {
                    let size = Size::new(bounds.width as f32, bounds.height as f32);
                    if let Err(error) = callback_layout
                        .borrow()
                        .layout(size, title_bar_inset as f32)
                    {
                        callback_error.record(error);
                    }
                })
            })
            .ok_or(UiError::Closed)??;
            self.state_mut(window_id).window = Some(WindowState {
                native,
                layout,
                style,
                applied_size: None,
                applied_position: None,
                applied_title_bar: None,
                applied_sidebar: None,
                applied_toolbar: None,
                // A window created after close requests starts with them handled.
                applied_close_requests: document.close_requests,
                closed: false,
            });
            self.opened_window = true;
        }
        let rebuild_structure = rebuild_structure || new_window;
        let state = self
            .state(window_id)
            .window
            .as_ref()
            .expect("a synchronized window has native state");
        let native_id = state.native;
        let event_route = self.event_route(window_id).map(route_token);
        let apply_title_bar = state.applied_title_bar != Some(title_bar);
        let placement = WindowPlacement::changes(
            new_window,
            apply_title_bar,
            (state.applied_size, state.applied_position),
            (size, position),
        );
        let apply_sidebar = state.applied_sidebar.as_ref() != Some(&sidebar);
        // The sidebar decides whether the toolbar includes its toggle, so both reapply together.
        let apply_toolbar = apply_sidebar || state.applied_toolbar.as_ref() != Some(&toolbar);
        let search_focus =
            |toolbar: &Option<Toolbar>| toolbar.as_ref().map_or(0, Toolbar::search_focus);
        let focus_search =
            search_focus(&toolbar) > state.applied_toolbar.as_ref().map_or(0, search_focus);
        let close = document.close_requests > state.applied_close_requests;
        // The search field takes focus once every window is synchronized, like other views.
        if focus_search {
            self.pending_search_focus.push(native_id);
        }
        cx.with_window(native_id, |window| -> Result<(), AppError> {
            window
                .actor_ref()
                .set_event_route(event_route)
                .map_err(UiError::from)?;
            if apply_title_bar {
                window.set_title_bar(title_bar.native())?;
            }
            if let Some(size) = placement.size {
                window.set_content_size(f64::from(size.width), f64::from(size.height))?;
            }
            match placement.position {
                Some(WindowPosition::At(position)) => {
                    window.set_position(position.x, position.y)?
                }
                Some(WindowPosition::Center) => window.center()?,
                None => {}
            }
            window.set_title(&title)?;
            window.set_identifier(id.as_deref())?;
            if apply_sidebar {
                match &sidebar {
                    Some(sidebar) => window.update_sidebar(&sidebar.native())?,
                    None => window.clear_sidebar()?,
                }
            }
            if apply_toolbar {
                window.set_toolbar(toolbar.as_ref().map(Native::native).as_ref())?;
            }
            // A saved frame replaces the declared size and position on a new window.
            if new_window && let Some(name) = &autosave {
                window.set_frame_autosave_name(name)?;
            }
            window.set_confirms_close(document.confirms_close);
            window.set_document_edited(document.edited)?;
            window.set_undo(document.undo.map(|undo| undo.native()));
            Ok(())
        })
        .ok_or(UiError::Closed)??;
        if close {
            self.state_mut(window_id)
                .window
                .as_mut()
                .expect("a synchronized window has native state")
                .applied_close_requests = document.close_requests;
            // Closing reports WillClose and DidClose, which remove the window.
            cx.with_window(native_id, |window| window.close())
                .ok_or(UiError::Closed)??;
            return Ok(());
        }
        let state = self
            .state_mut(window_id)
            .window
            .as_mut()
            .expect("a synchronized window has native state");
        state.applied_size = Some(size);
        state.applied_position = position;
        state.applied_title_bar = Some(title_bar);
        state.applied_sidebar = Some(sidebar);
        state.applied_toolbar = Some(toolbar);

        self.materialize_children(application, window_id)?;
        if rebuild_structure {
            cx.with_window(native_id, |window| -> Result<(), AppError> {
                self.attach_children(window.content_view()?, window_id)
            })
            .ok_or(UiError::Closed)??;
        }
        if rebuild_structure || self.titles_dirty {
            self.link_accessibility_titles(window_id)?;
        }
        let update_layout = self.layout_dirty || rebuild_structure;
        if update_layout {
            let children = self.content_snapshots(window_id)?;
            let state = self
                .state(window_id)
                .window
                .as_ref()
                .expect("a synchronized window has native state");
            *state.layout.borrow_mut() = HostLayout {
                children,
                padding: 0.0,
            };
            cx.with_window(native_id, |window| -> Result<(), AppError> {
                let content = window.content_view()?;
                content.set_needs_layout(true)?;
                content.layout_subtree_if_needed()?;
                Ok(())
            })
            .ok_or(UiError::Closed)??;
            self.pending_error.take()?;
        }
        if new_window {
            cx.with_window(native_id, |window| window.show())
                .ok_or(UiError::Closed)??;
        }
        // Sheets attach after the window is visible.
        self.synchronize_attachments(cx, native_id, window_id, rebuild_structure, update_layout)
    }

    fn materialize_children(
        &mut self,
        application: &Application,
        parent: NodeId,
    ) -> Result<(), AppError> {
        for child in self.children(parent).to_vec() {
            if self.state(child).native.is_none()
                && let RenderNode::View {
                    kind,
                    id,
                    title_bar_interactive,
                    help,
                    accessibility,
                    ..
                } = self.kind(child)
            {
                let native = NativeNode::create(
                    application,
                    &kind,
                    self.main_tasks.shared_sender(),
                    &self.gpu,
                    &self.pending_error,
                )?;
                native.identifier_view().set_identifier(id.as_deref())?;
                // A disabled view also disables the views inside it.
                if !self.tree.is_enabled(child) {
                    native.set_enabled(false)?;
                }
                if title_bar_interactive {
                    native.as_view().set_title_bar_interactive(true)?;
                }
                if help.is_some() {
                    native.set_tool_tip(help.as_deref())?;
                }
                if !accessibility.is_default() {
                    native.set_accessibility(&kind, &Accessibility::default(), &accessibility)?;
                }
                native
                    .as_view()
                    .actor_ref()
                    .set_event_route(self.event_route(child).map(route_token))
                    .map_err(UiError::from)?;
                self.state_mut(child).native = Some(Rc::new(native));
            }
            self.materialize_children(application, child)?;
        }
        Ok(())
    }

    /// Adds view children to `parent`; attachments are presented separately.
    fn attach_children(&self, parent: ViewRef<'_>, parent_id: NodeId) -> Result<(), AppError> {
        for child in self.children(parent_id) {
            let Some(native) = self.state(*child).native.as_ref() else {
                continue;
            };
            // Views already in place stay attached, so they keep keyboard focus.
            if !native.as_view().is_subview_of(parent)? {
                native.as_view().remove_from_superview()?;
                parent.add_subview(&native.as_view())?;
            }
            self.attach_contents(*child, native)?;
        }
        Ok(())
    }

    fn attach_contents(&self, id: NodeId, native: &NativeNode) -> Result<(), AppError> {
        match native {
            NativeNode::ScrollView(scroll, _) => self.attach_children(scroll.document_view(), id),
            NativeNode::TabView(tabs) => {
                let RenderNode::View {
                    kind: ViewKind::TabView { titles, selected },
                    ..
                } = self.kind(id)
                else {
                    return Err(AppError::InvalidTree);
                };
                let pages = self
                    .children(id)
                    .iter()
                    .filter_map(|page| Some((*page, self.state(*page).native.clone()?)))
                    .collect::<Vec<_>>();
                for (_, page) in &pages {
                    page.as_view().remove_from_superview()?;
                }
                let tabs_and_pages = pages
                    .iter()
                    .enumerate()
                    .map(|(index, (_, page))| {
                        (titles.get(index).map_or("", String::as_str), page.as_view())
                    })
                    .collect::<Vec<_>>();
                tabs.set_tabs(&tabs_and_pages)?;
                tabs.select(selected)?;
                for (page_id, page) in &pages {
                    self.attach_children(page.as_view(), *page_id)?;
                }
                Ok(())
            }
            NativeNode::List(list, rows) => {
                let (entries, selected, columns, summary) = match self.kind(id) {
                    RenderNode::View {
                        kind:
                            ViewKind::List {
                                sections, selected, ..
                            },
                        ..
                    } => (
                        sections
                            .iter()
                            .flat_map(|section| {
                                let header = section.title.clone().map(ListEntry::Header);
                                header
                                    .into_iter()
                                    .chain(section.ids.iter().cloned().map(ListEntry::Row))
                            })
                            .collect::<Vec<_>>(),
                        selected,
                        Vec::new(),
                        false,
                    ),
                    RenderNode::View {
                        kind:
                            ViewKind::Table {
                                rows,
                                selected,
                                columns,
                                summary,
                                ..
                            },
                        ..
                    } => (
                        rows.into_iter().map(ListEntry::Row).collect(),
                        selected,
                        columns,
                        summary,
                    ),
                    _ => return Err(AppError::InvalidTree),
                };
                let natives = self
                    .children(id)
                    .iter()
                    .filter_map(|row| Some((*row, self.state(*row).native.clone()?)))
                    .collect::<Vec<_>>();
                let views = natives
                    .iter()
                    .map(|(_, native)| native.as_view())
                    .collect::<Vec<_>>();
                // The summary row's cells come last, one per column.
                let summary_cells = if summary {
                    columns.len().max(1).min(views.len())
                } else {
                    0
                };
                let (row_views, summary_views) = views.split_at(views.len() - summary_cells);
                list.set_entries(&entries, row_views)?;
                list.set_summary(summary_views)?;
                list.select(selected.as_deref())?;
                // Text cells that keep the leading alignment follow their column's alignment.
                if !columns.is_empty() {
                    for (index, (row_id, native)) in natives.iter().enumerate() {
                        let alignment = columns[index % columns.len()].alignment;
                        if let (
                            NativeNode::TextField(field),
                            RenderNode::View {
                                kind: ViewKind::TextField { style, .. },
                                ..
                            },
                        ) = (native.as_ref(), self.kind(*row_id))
                            && style.alignment == TextAlignment::Leading
                        {
                            field.set_alignment(alignment.native())?;
                        }
                    }
                }
                // Each cell lays out at its bounds; `layout_hosted` fills in its snapshot.
                let mut layouts = Vec::with_capacity(natives.len());
                for (index, (row_id, native)) in natives.iter().enumerate() {
                    let layout = Rc::new(RefCell::new(HostLayout::default()));
                    let callback_layout = layout.clone();
                    let errors = rows.errors.clone();
                    let handler = move |bounds: zpd_appkit::geometry::Rect, _| {
                        let size = Size::new(bounds.width as f32, bounds.height as f32);
                        if let Err(error) = callback_layout.borrow().layout(size, 0.0) {
                            errors.record(error);
                        }
                    };
                    match index.checked_sub(row_views.len()) {
                        Some(column) => list.set_summary_layout_handler(column, handler)?,
                        None => list.set_row_layout_handler(index, handler)?,
                    }
                    layouts.push(layout);
                    self.attach_contents(*row_id, native)?;
                }
                *rows.layouts.borrow_mut() = layouts;
                Ok(())
            }
            _ => self.attach_children(native.as_view(), id),
        }
    }

    fn content_snapshots(
        &self,
        parent: NodeId,
    ) -> Result<Vec<LayoutSnapshot<NativeNode>>, AppError> {
        self.children(parent)
            .iter()
            .filter(|child| !self.kind(**child).is_attachment())
            .map(|child| self.build_layout_snapshot(*child))
            .collect()
    }

    fn build_layout_snapshot(&self, id: NodeId) -> Result<LayoutSnapshot<NativeNode>, AppError> {
        let RenderNode::View {
            kind,
            layout: mut style,
            ..
        } = self.kind(id)
        else {
            return Err(AppError::InvalidTree);
        };
        let native = self
            .state(id)
            .native
            .as_ref()
            .expect("materialized view nodes have native views")
            .clone();
        // Containers without a declared minimum follow their content instead.
        style.minimum_size = style
            .minimum_size
            .map(|declared| native.minimum_size(&kind, declared))
            .transpose()
            .map_err(AppError::Ui)?;
        style.content_size = native
            .content_size(&kind, style.content_size)
            .map_err(AppError::Ui)?;
        let content = self.content_snapshots(id)?;
        let (children, hosted) = match kind {
            ViewKind::ScrollView { .. }
            | ViewKind::TabView { .. }
            | ViewKind::List { .. }
            | ViewKind::Table { .. } => (Vec::new(), content),
            _ => (content, Vec::new()),
        };
        Ok(LayoutSnapshot {
            style,
            native,
            children,
            hosted,
        })
    }

    /// Presents attachments below `id` in tree order, parents first.
    fn synchronize_attachments(
        &mut self,
        cx: &MessageContext<'_, '_, Message>,
        window: ActorId,
        id: NodeId,
        rebuild: bool,
        relayout: bool,
    ) -> Result<(), AppError> {
        for child in self.children(id).to_vec() {
            if self.kind(child).is_attachment() {
                self.synchronize_attachment(cx, window, child, rebuild, relayout)?;
            }
            self.synchronize_attachments(cx, window, child, rebuild, relayout)?;
        }
        Ok(())
    }

    fn synchronize_attachment(
        &mut self,
        cx: &MessageContext<'_, '_, Message>,
        window: ActorId,
        id: NodeId,
        rebuild: bool,
        relayout: bool,
    ) -> Result<(), AppError> {
        let kind = self.kind(id);
        let route = self.event_route(id).map(route_token);
        let anchor = self
            .tree
            .node(id)
            .parent
            .and_then(|parent| self.state(parent).native.clone());
        let applied = self.state(id).applied.clone();
        let was_presented = applied.as_ref().is_some_and(RenderNode::is_presented);
        // A window shows one sheet at a time; retry after the current one ends.
        if kind.is_presented_sheet()
            && !was_presented
            && cx
                .with_window(window, |window| window.has_attached_sheet())
                .unwrap_or(false)
        {
            return Ok(());
        }
        match &kind {
            RenderNode::ContextMenu { items } => {
                let Some(anchor) = anchor else {
                    return Ok(());
                };
                if self.state(id).attachment.is_none() || applied.as_ref() != Some(&kind) {
                    // Drop the old menu first so its teardown cannot clear the new one.
                    self.state_mut(id).attachment = None;
                    let items = items.iter().map(Native::native).collect::<Vec<_>>();
                    let menu = ContextMenu::install(anchor.as_view(), &items, route)?;
                    self.state_mut(id).attachment = Some(Attachment::ContextMenu(menu));
                }
            }
            RenderNode::Popover {
                presented,
                edge,
                size,
            } => {
                let Some(anchor) = anchor else {
                    return Ok(());
                };
                let created = self.state(id).attachment.is_none();
                if created {
                    let popover = Popover::new(anchor.as_view())?;
                    let layout = Rc::new(RefCell::new(HostLayout::default()));
                    let callback_layout = layout.clone();
                    let callback_error = self.pending_error.clone();
                    popover.set_content_layout_handler(move |bounds| {
                        let size = Size::new(bounds.width as f32, bounds.height as f32);
                        if let Err(error) = callback_layout.borrow().layout(size, 0.0) {
                            callback_error.record(error);
                        }
                    })?;
                    popover.set_event_route(route)?;
                    self.state_mut(id).attachment = Some(Attachment::Popover { popover, layout });
                }
                let Some(Attachment::Popover { popover, layout }) = &self.state(id).attachment
                else {
                    unreachable!("the popover attachment was created above");
                };
                if created || rebuild {
                    self.attach_children(popover.content_view(), id)?;
                }
                if created || rebuild || relayout {
                    *layout.borrow_mut() = HostLayout {
                        children: self.content_snapshots(id)?,
                        padding: POPOVER_PADDING,
                    };
                    let fitted = match size {
                        Some(size) => *size,
                        None => layout.borrow().fitting_size()?,
                    };
                    popover.set_content_size(
                        f64::from(fitted.width.max(1.0)),
                        f64::from(fitted.height.max(1.0)),
                    )?;
                    popover.content_view().set_needs_layout(true)?;
                }
                if *presented && (created || !was_presented) && !popover.is_shown() {
                    popover.show(edge.native())?;
                } else if !*presented && popover.is_shown() {
                    popover.close()?;
                }
            }
            RenderNode::Alert { presented, config } => {
                if *presented && !was_presented {
                    self.state_mut(id).attachment = None;
                    let sheet = cx
                        .with_window(window, |window| {
                            AlertSheet::present(window, &config.native(), route)
                        })
                        .ok_or(UiError::Closed)??;
                    self.state_mut(id).attachment = Some(Attachment::Alert(Some(sheet)));
                } else if !*presented {
                    // Dropping a sheet that is still open dismisses it.
                    self.state_mut(id).attachment = None;
                }
            }
            RenderNode::FileDialog { presented, config } => {
                if *presented && !was_presented {
                    self.state_mut(id).attachment = None;
                    let sheet = cx
                        .with_window(window, |window| {
                            FileDialogSheet::present(window, &config.native(), route)
                        })
                        .ok_or(UiError::Closed)??;
                    self.state_mut(id).attachment = Some(Attachment::FileDialog(Some(sheet)));
                } else if !*presented {
                    self.state_mut(id).attachment = None;
                }
            }
            RenderNode::ColorPanel {
                presented,
                color,
                shows_alpha,
            } => {
                if *presented && !was_presented {
                    self.state_mut(id).attachment = None;
                    let session = cx
                        .with_window(window, |window| {
                            ColorPanelSession::present(window, color.native(), *shows_alpha, route)
                        })
                        .ok_or(UiError::Closed)??;
                    self.state_mut(id).attachment = Some(Attachment::ColorPanel(Some(session)));
                } else if *presented {
                    if let Some(Attachment::ColorPanel(Some(session))) = &self.state(id).attachment
                        && !colors_match(session.color()?.shared(), *color)
                    {
                        session.set_color(color.native())?;
                    }
                } else {
                    self.state_mut(id).attachment = None;
                }
            }
            _ => {}
        }
        self.state_mut(id).applied = Some(kind);
        Ok(())
    }

    /// Enables or disables the natives of `id` and of the views inside it.
    fn apply_enabled(&self, id: NodeId) -> Result<(), AppError> {
        for node in self.tree.subtree(id) {
            if let Some(native) = self.state(node).native.as_ref() {
                native.set_enabled(self.tree.is_enabled(node))?;
            }
        }
        Ok(())
    }

    fn update_native(
        &self,
        id: NodeId,
        old: &RenderNode,
        new: &RenderNode,
    ) -> Result<(), AppError> {
        let Some(native) = self.state(id).native.as_ref() else {
            return Ok(());
        };
        let (
            RenderNode::View {
                kind: old_kind,
                id: old_id,
                title_bar_interactive: old_interactive,
                help: old_help,
                accessibility: old_accessibility,
                ..
            },
            RenderNode::View {
                kind: new_kind,
                id: new_id,
                title_bar_interactive: new_interactive,
                help: new_help,
                accessibility: new_accessibility,
                ..
            },
        ) = (old, new)
        else {
            return Ok(());
        };
        if old_id != new_id {
            native.identifier_view().set_identifier(new_id.as_deref())?;
        }
        if old_interactive != new_interactive {
            native
                .as_view()
                .set_title_bar_interactive(*new_interactive)?;
        }
        if old_help != new_help {
            native.set_tool_tip(new_help.as_deref())?;
        }
        native.apply(Some(old_kind), new_kind)?;
        if old_accessibility != new_accessibility {
            native.set_accessibility(new_kind, old_accessibility, new_accessibility)?;
            if new_accessibility.labeled_by.is_none() && old_accessibility.labeled_by.is_some() {
                native
                    .accessibility_view()
                    .set_accessibility_title_element(None)?;
            }
            if new_accessibility.value.is_some()
                && old_accessibility.value != new_accessibility.value
            {
                native
                    .accessibility_view()
                    .post_accessibility_notification(AccessibilityNotification::ValueChanged)?;
            }
        }
        Ok(())
    }

    /// Names views declared with `labeled_by` after the view with that ID in `root`.
    fn link_accessibility_titles(&self, root: NodeId) -> Result<(), AppError> {
        let mut ids = HashMap::new();
        let mut labeled = Vec::new();
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if let Some(RenderNode::View {
                id, accessibility, ..
            }) = self.value(node)
            {
                if let Some(id) = id {
                    ids.entry(id.as_str()).or_insert(node);
                }
                if let Some(target) = &accessibility.labeled_by {
                    labeled.push((node, target.as_str()));
                }
            }
            // Children are visited in declaration order, so the first view with an ID wins.
            pending.extend(self.children(node).iter().rev());
        }
        for (node, target) in labeled {
            let Some(native) = self.state(node).native.as_ref() else {
                continue;
            };
            let title = ids
                .get(target)
                .and_then(|title| self.state(*title).native.as_ref());
            native
                .accessibility_view()
                .set_accessibility_title_element(title.map(|title| title.accessibility_view()))?;
        }
        Ok(())
    }
}

impl RenderBackend<RenderNode> for AppKitBackend {
    type NodeId = NodeId;

    fn create_context<'a>(&'a self, store_context: StoreContext<'a>) -> Context<'a> {
        Context::new(
            store_context,
            Some(self.main_tasks.shared_sender()),
            &SystemClipboard,
            &SystemSettings,
        )
    }

    fn root(&self) -> Self::NodeId {
        NodeTree::<NodeState>::ROOT
    }

    fn create(&mut self, value: &RenderNode, event_route: Option<EventRouteId>) -> Self::NodeId {
        self.structure_dirty = true;
        self.layout_dirty = true;
        let id = self.tree.create(value, event_route);
        if let RenderNode::View { kind, .. } = value
            && ViewKind::requests_focus(None, kind)
        {
            self.pending_focus.push(id);
        }
        id
    }

    fn update(&mut self, id: Self::NodeId, value: &RenderNode) {
        let old = self.kind(id);
        let mut new = value.clone();
        new.adopt_canvas(&old);
        if let (RenderNode::View { kind: old_kind, .. }, RenderNode::View { kind, .. }) =
            (&old, &new)
            && ViewKind::requests_focus(Some(old_kind), kind)
        {
            self.pending_focus.push(id);
        }
        if let Err(error) = self.update_native(id, &old, &new) {
            self.record_error(error);
        }
        if let (
            RenderNode::View {
                id: old_id,
                accessibility: old_accessibility,
                ..
            },
            RenderNode::View {
                id: new_id,
                accessibility: new_accessibility,
                ..
            },
        ) = (&old, &new)
            && (old_id != new_id || old_accessibility.labeled_by != new_accessibility.labeled_by)
        {
            self.titles_dirty = true;
        }
        // List sections are applied together with their rows.
        if let (
            RenderNode::View {
                kind: ViewKind::List { sections: old, .. },
                ..
            },
            RenderNode::View {
                kind: ViewKind::List { sections: new, .. },
                ..
            },
        ) = (&old, &new)
            && old != new
        {
            self.structure_dirty = true;
        }
        // Table rows and columns are applied together with their cells.
        if let (
            RenderNode::View {
                kind:
                    ViewKind::Table {
                        columns: old_columns,
                        rows: old_rows,
                        ..
                    },
                ..
            },
            RenderNode::View {
                kind:
                    ViewKind::Table {
                        columns: new_columns,
                        rows: new_rows,
                        ..
                    },
                ..
            },
        ) = (&old, &new)
            && (old_columns != new_columns || old_rows != new_rows)
        {
            self.structure_dirty = true;
        }
        // Tab titles are applied together with their pages.
        if let (
            RenderNode::View {
                kind: ViewKind::TabView { titles: old, .. },
                ..
            },
            RenderNode::View {
                kind: ViewKind::TabView { titles: new, .. },
                ..
            },
        ) = (&old, &new)
            && old != new
        {
            self.structure_dirty = true;
        }
        let enabled_changed = matches!(
            (&old, &new),
            (RenderNode::View { enabled: old, .. }, RenderNode::View { enabled: new, .. })
                if old != new
        );
        self.tree.node_mut(id).value = Some(new);
        if enabled_changed && let Err(error) = self.apply_enabled(id) {
            self.record_error(error);
        }
        self.layout_dirty = true;
    }

    fn set_event_route(&mut self, id: Self::NodeId, event_route: Option<EventRouteId>) {
        self.tree.node_mut(id).event_route = event_route;
        let token = event_route.map(route_token);
        let state = self.state(id);
        let result = match (&state.native, &state.attachment) {
            (Some(native), _) => native
                .as_view()
                .actor_ref()
                .set_event_route(token)
                .map_err(UiError::from),
            (None, Some(attachment)) => attachment.set_event_route(token),
            (None, None) => Ok(()),
        };
        if let Err(error) = result {
            self.record_error(AppError::Ui(error));
        }
    }

    fn insert_child(&mut self, parent: Self::NodeId, index: usize, child: Self::NodeId) {
        self.tree.insert_child(parent, index, child);
        self.structure_dirty = true;
        self.layout_dirty = true;
    }

    fn remove(&mut self, id: Self::NodeId) {
        self.remove_subtree(id);
        self.structure_dirty = true;
        self.layout_dirty = true;
    }

    fn move_child(&mut self, parent: Self::NodeId, index: usize, child: Self::NodeId) {
        if !self.tree.is_at(parent, index, child) {
            self.insert_child(parent, index, child);
        }
    }
}

fn route_token(route: EventRouteId) -> EventRouteToken {
    EventRouteToken::new(route.into_raw())
}

/// Compares colors after a round trip through AppKit's color conversion.
fn colors_match(first: Color, second: Color) -> bool {
    const TOLERANCE: f64 = 1.0 / 512.0;
    [
        first.red - second.red,
        first.green - second.green,
        first.blue - second.blue,
        first.alpha - second.alpha,
    ]
    .iter()
    .all(|difference| difference.abs() < TOLERANCE)
}

#[cfg(test)]
mod tests;
