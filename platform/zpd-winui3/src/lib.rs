//! Main-thread-safe Rust bindings for WinUI 3.

#![cfg(target_os = "windows")]

mod canvas;
mod clipboard;
mod control;
mod ffi;
mod presentation;
mod settings;

pub use canvas::{
    Canvas, CanvasDelegate, CanvasFrame, CanvasHandle, CanvasInput, CanvasMode, Cursor,
    DrawContext, Font, GradientStop, ImageData, LineCap, LineJoin, Modifiers, Paint, Path,
    PathElement, PointerPhase, Rect, Stroke, TextMetrics, Transform, measure_text,
};
pub use clipboard::Clipboard;
pub use control::{
    BoolProperty, Color, Control, ControlEvent, ControlKind, LIST_ROW_INSET, ListEntry,
    NavigationItem, NumberProperty, ParagraphStyle, RichRun, RichText, ScrollAlignment,
    SystemColor, TextColor, TextProperty, TextStyle, TextStyleAlignment, TextTraits,
};
pub use presentation::{
    Dialog, DialogConfig, DialogResult, FileDialogMode, FileDialogOptions, Placement, Popover,
};
pub use settings::Settings;

use std::cell::RefCell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

static APPLICATION_OWNED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i32);

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "WinUI 3 operation failed with HRESULT 0x{:08X}",
            self.0
        )
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Describes the last native failure on the calling thread.
    ///
    /// Read it right after an operation fails; later calls replace it.
    #[must_use]
    pub fn last_message() -> String {
        // SAFETY: The thread-local native string stays valid until the next call on this thread.
        unsafe { string_from_ref(ffi::zpd_winui3_last_error()) }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplicationCreateError {
    AlreadyCreated,
}

impl std::fmt::Display for ApplicationCreateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a WinUI Application has already been created")
    }
}

impl std::error::Error for ApplicationCreateError {}

fn check(status: i32) -> Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(Error(status))
    }
}

fn abort_on_panic(body: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(body)).is_err() {
        std::process::abort();
    }
}

pub struct Application {
    _main_thread: PhantomData<Rc<()>>,
}

impl Application {
    pub fn new() -> std::result::Result<Self, ApplicationCreateError> {
        APPLICATION_OWNED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| ApplicationCreateError::AlreadyCreated)?;
        Ok(Self {
            _main_thread: PhantomData,
        })
    }

    /// Starts WinUI and invokes `launched` on its UI thread.
    pub fn run<F, S>(self, launched: F) -> Result<()>
    where
        F: FnOnce(&ApplicationContext) -> S + 'static,
        S: 'static,
    {
        struct State<F, S> {
            callback: Option<F>,
            application_state: Option<S>,
        }

        unsafe extern "C" fn launch<F, S>(context: *const ffi::AppContext, data: *const c_void)
        where
            F: FnOnce(&ApplicationContext) -> S,
        {
            abort_on_panic(|| {
                // SAFETY: Native code invokes this with the allocation transferred below.
                let state = unsafe { &mut *data.cast_mut().cast::<State<F, S>>() };
                let callback = state.callback.take().expect("launch callback ran twice");
                // SAFETY: The launch context owns a live dispatcher for this callback.
                let dispatcher = unsafe { ffi::zpd_winui3_app_dispatcher(context) };
                let context = ApplicationContext {
                    dispatcher: DispatcherQueue {
                        raw: NonNull::new(dispatcher)
                            .expect("WinUI launch did not provide a DispatcherQueue"),
                    },
                    _main_thread: PhantomData,
                };
                state.application_state = Some(callback(&context));
            });
        }

        unsafe extern "C" fn release<F, S>(data: *const c_void) {
            if !data.is_null() {
                // SAFETY: Native code releases the one Box transferred to it exactly once.
                unsafe { drop(Box::from_raw(data.cast_mut().cast::<State<F, S>>())) };
            }
        }

        let state: *mut State<F, S> = Box::into_raw(Box::new(State {
            callback: Some(launched),
            application_state: None,
        }));
        // SAFETY: `state` remains owned by native code until `release` is called.
        check(unsafe {
            ffi::zpd_winui3_application_run(state.cast(), launch::<F, S>, release::<F, S>)
        })
    }
}

impl Drop for Application {
    fn drop(&mut self) {
        APPLICATION_OWNED.store(false, Ordering::Release);
    }
}

pub struct ApplicationContext {
    dispatcher: DispatcherQueue,
    _main_thread: PhantomData<Rc<()>>,
}

impl Clone for ApplicationContext {
    fn clone(&self) -> Self {
        Self {
            dispatcher: self.dispatcher.clone(),
            _main_thread: PhantomData,
        }
    }
}

impl ApplicationContext {
    #[must_use]
    pub fn dispatcher_queue(&self) -> DispatcherQueue {
        self.dispatcher.clone()
    }

    pub fn create_window(&self) -> Result<Window> {
        self.create_styled_window(WindowStyle::Normal)
    }

    pub fn create_styled_window(&self, style: WindowStyle) -> Result<Window> {
        // SAFETY: ApplicationContext is restricted to the initialized UI thread.
        let raw = unsafe { ffi::zpd_winui3_window_create_styled(style as i32) };
        Ok(Window {
            raw: NonNull::new(raw).ok_or(Error(-1))?,
            _main_thread: PhantomData,
        })
    }

    /// Runs `callback` once if Windows ends the session while the app runs.
    pub fn set_session_end_handler<F: FnOnce() + 'static>(&self, callback: F) {
        fn install<F: FnMut() + 'static>(callback: F) {
            let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
            // SAFETY: Native code takes ownership of one Rc strong reference.
            unsafe {
                ffi::zpd_winui3_set_session_end_handler(
                    callback.cast(),
                    invoke_unit::<F>,
                    release_callback::<F>,
                );
            }
        }

        let mut callback = Some(callback);
        install(move || {
            if let Some(callback) = callback.take() {
                callback();
            }
        });
    }

    pub fn exit(&self) -> Result<()> {
        // SAFETY: ApplicationContext is restricted to the initialized UI thread.
        check(unsafe { ffi::zpd_winui3_application_exit() })
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DispatcherQueuePriority {
    Low = -10,
    #[default]
    Normal = 0,
    High = 10,
}

pub struct DispatcherQueue {
    raw: NonNull<ffi::DispatcherQueue>,
}

// SAFETY: The native DispatcherQueue wrapper holds an agile WinRT dispatcher reference.
unsafe impl Send for DispatcherQueue {}
// SAFETY: TryEnqueue may be called concurrently and COM manages the shared reference.
unsafe impl Sync for DispatcherQueue {}

impl Clone for DispatcherQueue {
    fn clone(&self) -> Self {
        // SAFETY: `self.raw` owns a live native dispatcher wrapper.
        let raw = unsafe { ffi::zpd_winui3_dispatcher_clone(self.raw.as_ptr()) };
        Self {
            raw: NonNull::new(raw).expect("failed to clone DispatcherQueue"),
        }
    }
}

impl DispatcherQueue {
    pub fn try_enqueue<F>(&self, priority: DispatcherQueuePriority, task: F) -> bool
    where
        F: FnOnce() + Send + 'static,
    {
        struct Task<F>(Option<F>);

        unsafe extern "C" fn invoke<F: FnOnce()>(data: *const c_void) {
            abort_on_panic(|| {
                // SAFETY: The allocation is kept alive by native code during this call.
                let task = unsafe { &mut *data.cast_mut().cast::<Task<F>>() };
                task.0.take().expect("dispatcher task ran twice")();
            });
        }

        unsafe extern "C" fn release<F>(data: *const c_void) {
            if !data.is_null() {
                // SAFETY: Native code consumes the transferred Box exactly once.
                unsafe { drop(Box::from_raw(data.cast_mut().cast::<Task<F>>())) };
            }
        }

        let task = Box::into_raw(Box::new(Task(Some(task))));
        // SAFETY: Native code takes ownership of `task`, including when enqueue fails.
        unsafe {
            ffi::zpd_winui3_dispatcher_try_enqueue(
                self.raw.as_ptr(),
                priority as i32,
                task.cast(),
                invoke::<F>,
                release::<F>,
            )
        }
    }
}

impl Drop for DispatcherQueue {
    fn drop(&mut self) {
        // SAFETY: This releases one independently owned native wrapper.
        unsafe { ffi::zpd_winui3_dispatcher_release(self.raw.as_ptr()) };
    }
}

/// Owns a UI-thread callback scheduled through a DispatcherQueue.
pub struct DispatcherQueueSource<'callback> {
    raw: NonNull<ffi::DispatcherQueueSource>,
    _callback: PhantomData<&'callback mut ()>,
    _main_thread: PhantomData<Rc<()>>,
}

impl DispatcherQueue {
    pub fn create_source<'callback, F>(
        &self,
        callback: F,
    ) -> Result<DispatcherQueueSource<'callback>>
    where
        F: FnMut() + 'callback,
    {
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code takes ownership of one Rc strong reference,
        // including when source creation fails.
        let raw = unsafe {
            ffi::zpd_winui3_dispatcher_source_create(
                self.raw.as_ptr(),
                callback.cast(),
                invoke_unit::<F>,
                release_callback::<F>,
            )
        };
        Ok(DispatcherQueueSource {
            raw: NonNull::new(raw).ok_or(Error(-1))?,
            _callback: PhantomData,
            _main_thread: PhantomData,
        })
    }
}

impl DispatcherQueueSource<'_> {
    pub fn signaler(&self) -> Result<DispatcherQueueSignaler> {
        // SAFETY: `self.raw` identifies a live source on its UI thread.
        let raw = unsafe { ffi::zpd_winui3_dispatcher_source_signaler(self.raw.as_ptr()) };
        Ok(DispatcherQueueSignaler {
            raw: NonNull::new(raw).ok_or(Error(-1))?,
        })
    }
}

impl Drop for DispatcherQueueSource<'_> {
    fn drop(&mut self) {
        // SAFETY: The source and its callback are released once on the UI thread.
        unsafe { ffi::zpd_winui3_dispatcher_source_release(self.raw.as_ptr()) };
    }
}

/// Thread-safe weak signal handle for a DispatcherQueueSource.
pub struct DispatcherQueueSignaler {
    raw: NonNull<ffi::DispatcherQueueSignaler>,
}

// SAFETY: Native signalers contain only a synchronized weak source reference.
unsafe impl Send for DispatcherQueueSignaler {}
// SAFETY: Native signal operations synchronize all shared source state.
unsafe impl Sync for DispatcherQueueSignaler {}

impl Clone for DispatcherQueueSignaler {
    fn clone(&self) -> Self {
        // SAFETY: `self.raw` identifies a live signaler wrapper.
        let raw = unsafe { ffi::zpd_winui3_dispatcher_signaler_clone(self.raw.as_ptr()) };
        Self {
            raw: NonNull::new(raw).expect("failed to clone DispatcherQueueSignaler"),
        }
    }
}

impl DispatcherQueueSignaler {
    /// Schedules the source callback without invoking it inline.
    #[must_use]
    pub fn signal(&self) -> bool {
        // SAFETY: Native signalers may be used concurrently from any thread.
        unsafe { ffi::zpd_winui3_dispatcher_signaler_signal(self.raw.as_ptr()) }
    }
}

impl Drop for DispatcherQueueSignaler {
    fn drop(&mut self) {
        // SAFETY: This releases one independently owned signaler wrapper.
        unsafe { ffi::zpd_winui3_dispatcher_signaler_release(self.raw.as_ptr()) };
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SystemBackdrop {
    #[default]
    None = 0,
    Mica = 1,
    DesktopAcrylic = 2,
}

pub struct Window {
    raw: NonNull<ffi::Window>,
    _main_thread: PhantomData<Rc<()>>,
}

impl Window {
    pub fn set_title(&self, title: &str) -> Result<()> {
        // SAFETY: The window is live and the string is borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_window_set_title(self.raw.as_ptr(), ffi::StringRef::new(title))
        })
    }

    pub fn resize(&self, width: i32, height: i32) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_resize(self.raw.as_ptr(), width, height) })
    }

    pub fn activate(&self) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_activate(self.raw.as_ptr()) })
    }

    pub fn close(&self) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_close(self.raw.as_ptr()) })
    }

    pub fn set_content(&self, content: Option<&impl AsElement>) -> Result<()> {
        let raw = content.map_or(std::ptr::null(), |value| value.as_element().as_ptr());
        // SAFETY: Both handles are live and native code retains the XAML element.
        check(unsafe { ffi::zpd_winui3_window_set_content(self.raw.as_ptr(), raw) })
    }

    pub fn set_extends_content_into_title_bar(&self, enabled: bool) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_window_extend_content_into_title_bar(self.raw.as_ptr(), enabled)
        })
    }

    pub fn set_title_bar(&self, element: Option<&impl AsElement>) -> Result<()> {
        let raw = element.map_or(std::ptr::null(), |value| value.as_element().as_ptr());
        // SAFETY: Both handles are live and WinUI retains the title-bar element.
        check(unsafe { ffi::zpd_winui3_window_set_title_bar(self.raw.as_ptr(), raw) })
    }

    pub fn set_system_backdrop(&self, backdrop: SystemBackdrop) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_set_backdrop(self.raw.as_ptr(), backdrop as i32) })
    }

    pub fn set_menu_bar<F>(&self, menu_bar: &MenuBar, callback: F) -> Result<()>
    where
        F: FnMut(&str) + 'static,
    {
        let native = NativeMenuBar::new(menu_bar);
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code owns the transferred Rc and only borrows menu data for this call.
        check(unsafe {
            ffi::zpd_winui3_window_set_menu_bar(
                self.raw.as_ptr(),
                native.raw.as_ptr(),
                native.raw.len(),
                callback.cast(),
                invoke_string::<F>,
                release_callback::<F>,
            )
        })
    }

    pub fn clear_menu_bar(&self) -> Result<()> {
        // SAFETY: The window is live and clears its owned callback state.
        check(unsafe { ffi::zpd_winui3_window_clear_menu_bar(self.raw.as_ptr()) })
    }

    /// Sizes the client area in device-independent pixels, keeping the frame's top-left corner.
    pub fn resize_client(&self, width: f64, height: f64) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_resize_client(self.raw.as_ptr(), width, height) })
    }

    /// Moves the frame's top-left corner to `x`, `y` in device-independent pixels.
    pub fn move_to(&self, x: f64, y: f64) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_move(self.raw.as_ptr(), x, y) })
    }

    /// Centers the window in the work area of its display.
    pub fn center(&self) -> Result<()> {
        // SAFETY: The window is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_window_center(self.raw.as_ptr()) })
    }

    /// Invokes `callback` once the window has closed.
    pub fn set_closed<F: FnMut() + 'static>(&self, callback: F) -> Result<()> {
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code takes ownership of one Rc strong reference.
        check(unsafe {
            ffi::zpd_winui3_window_set_closed_handler(
                self.raw.as_ptr(),
                callback.cast(),
                invoke_unit::<F>,
                release_callback::<F>,
            )
        })
    }

    /// Installs the handler for toolbar, close request, and undo events.
    pub fn set_event_handler<F: FnMut(WindowEvent) + 'static>(&self, callback: F) -> Result<()> {
        unsafe extern "C" fn invoke<F: FnMut(WindowEvent)>(
            data: *const c_void,
            event: *const ffi::Event,
        ) {
            abort_on_panic(|| {
                // SAFETY: Native code passes a live event for this synchronous call.
                let Some(event) = (unsafe { WindowEvent::from_native(&*event) }) else {
                    return;
                };
                // SAFETY: This callback was installed with an Rc-backed state of type F.
                let callback = unsafe { clone_callback::<F>(data) };
                if let Ok(mut callback) = callback.try_borrow_mut() {
                    callback(event);
                }
            });
        }

        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code takes ownership of one Rc strong reference.
        check(unsafe {
            ffi::zpd_winui3_window_set_event_handler(
                self.raw.as_ptr(),
                callback.cast(),
                invoke::<F>,
                release_callback::<F>,
            )
        })
    }

    /// Shows `items` in a command bar above the content; no items hide it.
    pub fn set_toolbar(&self, items: &[ToolbarItem<'_>]) -> Result<()> {
        let empty = ffi::StringRef::new("");
        let raw: Vec<_> = items
            .iter()
            .map(|item| match *item {
                ToolbarItem::Button {
                    id,
                    label,
                    glyph,
                    enabled,
                } => ffi::ToolbarItem {
                    kind: 0,
                    id: ffi::StringRef::new(id),
                    label: ffi::StringRef::new(label),
                    glyph: ffi::StringRef::new(glyph.unwrap_or("")),
                    enabled,
                    value: empty,
                    placeholder: empty,
                },
                ToolbarItem::Search { value, placeholder } => ffi::ToolbarItem {
                    kind: 1,
                    id: empty,
                    label: empty,
                    glyph: empty,
                    enabled: true,
                    value: ffi::StringRef::new(value),
                    placeholder: ffi::StringRef::new(placeholder),
                },
                ToolbarItem::FlexibleSpace => ffi::ToolbarItem {
                    kind: 2,
                    id: empty,
                    label: empty,
                    glyph: empty,
                    enabled: true,
                    value: empty,
                    placeholder: empty,
                },
            })
            .collect();
        // SAFETY: The window is live and the item strings outlive the call.
        check(unsafe {
            ffi::zpd_winui3_window_set_toolbar(self.raw.as_ptr(), raw.as_ptr(), raw.len())
        })
    }

    /// Asks screen readers to speak `text` without moving focus.
    pub fn announce(&self, text: &str, priority: AnnouncementPriority) -> Result<()> {
        // SAFETY: The window is live and the text is borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_window_announce(
                self.raw.as_ptr(),
                ffi::StringRef::new(text),
                priority as i32,
            )
        })
    }

    /// Sets whether closing asks first, and the app's undo history as `(can_undo, can_redo)`.
    pub fn set_document(&self, confirms_close: bool, undo: Option<(bool, bool)>) -> Result<()> {
        let (can_undo, can_redo) = undo.unwrap_or_default();
        // SAFETY: The window is live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_window_set_document(
                self.raw.as_ptr(),
                confirms_close,
                undo.is_some(),
                can_undo,
                can_redo,
            )
        })
    }

    /// Restores the placement saved under `name`, and saves it when the window closes.
    pub fn set_autosave(&self, name: &str) -> Result<()> {
        // SAFETY: The window is live and the name is borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_window_set_autosave(self.raw.as_ptr(), ffi::StringRef::new(name))
        })
    }

    /// Lets clicks under the title bar reach `elements` instead of moving the window.
    pub fn set_title_bar_passthrough(&self, elements: &[ElementRef<'_>]) -> Result<()> {
        let raw: Vec<_> = elements.iter().map(ElementRef::as_ptr).collect();
        // SAFETY: Every element is live; native code keeps weak references.
        check(unsafe {
            ffi::zpd_winui3_window_set_passthrough(self.raw.as_ptr(), raw.as_ptr(), raw.len())
        })
    }

    /// Returns whether a dialog or file picker is open on this window.
    #[must_use]
    pub fn has_sheet(&self) -> bool {
        // SAFETY: The window is live on the UI thread.
        unsafe { ffi::zpd_winui3_window_has_sheet(self.raw.as_ptr()) }
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowStyle {
    #[default]
    Normal = 0,
    /// An always-on-top utility window hidden from the task switcher.
    Panel = 1,
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: This owned wrapper is released exactly once on the UI thread.
        unsafe { ffi::zpd_winui3_window_release(self.raw.as_ptr()) };
    }
}

pub struct ElementRef<'element> {
    raw: NonNull<ffi::Element>,
    _element: PhantomData<&'element ()>,
    _main_thread: PhantomData<Rc<()>>,
}

impl ElementRef<'_> {
    fn as_ptr(&self) -> *const ffi::Element {
        self.raw.as_ptr()
    }
}

struct OwnedElement {
    raw: NonNull<ffi::Element>,
    _main_thread: PhantomData<Rc<()>>,
}

impl OwnedElement {
    unsafe fn from_raw(raw: *mut ffi::Element) -> Result<Self> {
        Ok(Self {
            raw: NonNull::new(raw).ok_or(Error(-1))?,
            _main_thread: PhantomData,
        })
    }

    fn as_element(&self) -> ElementRef<'_> {
        ElementRef {
            raw: self.raw,
            _element: PhantomData,
            _main_thread: PhantomData,
        }
    }
}

impl Drop for OwnedElement {
    fn drop(&mut self) {
        // SAFETY: This owned native element wrapper is released exactly once.
        unsafe { ffi::zpd_winui3_element_release(self.raw.as_ptr()) };
    }
}

pub trait AsElement {
    fn as_element(&self) -> ElementRef<'_>;

    fn set_margin(&self, value: Thickness) -> Result<()> {
        let raw = ffi::Thickness {
            left: value.left,
            top: value.top,
            right: value.right,
            bottom: value.bottom,
        };
        // SAFETY: The element is live and the call is synchronous.
        check(unsafe { ffi::zpd_winui3_element_set_margin(self.as_element().raw.as_ptr(), raw) })
    }

    fn set_width(&self, value: f64) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_element_set_width(self.as_element().raw.as_ptr(), value) })
    }

    fn set_height(&self, value: f64) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_element_set_height(self.as_element().raw.as_ptr(), value) })
    }

    fn set_horizontal_alignment(&self, value: HorizontalAlignment) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_element_set_horizontal_alignment(
                self.as_element().raw.as_ptr(),
                value as i32,
            )
        })
    }

    fn set_vertical_alignment(&self, value: VerticalAlignment) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_element_set_vertical_alignment(
                self.as_element().raw.as_ptr(),
                value as i32,
            )
        })
    }

    /// Places the element inside its parent Canvas.
    fn set_frame(&self, x: f64, y: f64, width: f64, height: f64) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_element_set_frame(self.as_element().raw.as_ptr(), x, y, width, height)
        })
    }

    /// Shows `items` on right-click and reports chosen item ids to `callback`.
    fn set_context_menu<F>(&self, items: &[MenuFlyoutItemBase], callback: F) -> Result<()>
    where
        F: FnMut(&str) + 'static,
    {
        let native: Vec<_> = items.iter().map(NativeMenuItem::new).collect();
        let raw: Vec<_> = native.iter().map(|item| item.raw).collect();
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code owns the transferred Rc and borrows menu data for this call.
        check(unsafe {
            ffi::zpd_winui3_element_set_context_menu(
                self.as_element().raw.as_ptr(),
                raw.as_ptr(),
                raw.len(),
                callback.cast(),
                invoke_string::<F>,
                release_callback::<F>,
            )
        })
    }

    fn clear_context_menu(&self) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_element_clear_context_menu(self.as_element().raw.as_ptr()) })
    }

    /// Measures the size the element wants within the available size; infinite axes stay open.
    fn measure(&self, available_width: f64, available_height: f64) -> Result<(f64, f64)> {
        let (mut width, mut height) = (0.0, 0.0);
        // SAFETY: The element is live and both outputs outlive the call.
        check(unsafe {
            ffi::zpd_winui3_element_measure(
                self.as_element().raw.as_ptr(),
                available_width,
                available_height,
                &raw mut width,
                &raw mut height,
            )
        })?;
        Ok((width, height))
    }

    /// Shows `text` while the pointer rests on the element; `None` removes it.
    fn set_tool_tip(&self, text: Option<&str>) -> Result<()> {
        // SAFETY: The element is live and the text is borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_element_set_tool_tip(
                self.as_element().raw.as_ptr(),
                ffi::StringRef::new(text.unwrap_or("")),
            )
        })
    }

    /// Sets the automation id that scroll viewers reveal elements by.
    fn set_identifier(&self, id: Option<&str>) -> Result<()> {
        // SAFETY: The element is live and the id is borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_element_set_identifier(
                self.as_element().raw.as_ptr(),
                ffi::StringRef::new(id.unwrap_or("")),
            )
        })
    }

    /// Sets what screen readers report for the element.
    ///
    /// `None` restores the element's own name, help text, or status.
    fn set_accessibility(
        &self,
        name: Option<&str>,
        help_text: Option<&str>,
        item_status: Option<&str>,
        view: AccessibilityView,
    ) -> Result<()> {
        // SAFETY: The element is live and the strings are borrowed for this call.
        check(unsafe {
            ffi::zpd_winui3_element_set_accessibility(
                self.as_element().raw.as_ptr(),
                ffi::StringRef::new(name.unwrap_or("")),
                ffi::StringRef::new(help_text.unwrap_or("")),
                ffi::StringRef::new(item_status.unwrap_or("")),
                view as i32,
            )
        })
    }

    /// Names the element after `label`; `None` removes the link.
    fn set_labeled_by(&self, label: Option<ElementRef<'_>>) -> Result<()> {
        let label = label.map_or(std::ptr::null(), |label| label.raw.as_ptr().cast_const());
        // SAFETY: Both elements are live on the UI thread.
        check(unsafe {
            ffi::zpd_winui3_element_set_labeled_by(self.as_element().raw.as_ptr(), label)
        })
    }

    /// Moves keyboard focus to the element.
    fn focus(&self) -> Result<()> {
        // SAFETY: The element is live on the UI thread.
        check(unsafe { ffi::zpd_winui3_element_focus(self.as_element().raw.as_ptr()) })
    }

    /// Returns the height of the element's top part under the window's title bar.
    fn title_bar_inset(&self) -> f64 {
        // SAFETY: The element is live on the UI thread.
        unsafe { ffi::zpd_winui3_element_title_bar_inset(self.as_element().raw.as_ptr()) }
    }
}

impl AsElement for ElementRef<'_> {
    fn as_element(&self) -> ElementRef<'_> {
        ElementRef {
            raw: self.raw,
            _element: PhantomData,
            _main_thread: PhantomData,
        }
    }
}

macro_rules! element_type {
    ($name:ident) => {
        impl AsElement for $name {
            fn as_element(&self) -> ElementRef<'_> {
                self.element.as_element()
            }
        }
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thickness {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Thickness {
    pub const fn uniform(value: f64) -> Self {
        Self {
            left: value,
            top: value,
            right: value,
            bottom: value,
        }
    }
}

/// Which UI Automation views include an element.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccessibilityView {
    /// The element's own choice: controls appear, panels do not.
    #[default]
    Default = 0,
    /// Hidden from screen readers.
    Raw = 1,
    /// Read by screen readers, such as a named panel.
    Content = 2,
}

/// How an announcement treats speech already queued.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnnouncementPriority {
    /// Speaks only the latest queued announcement.
    Low = 0,
    /// Speaks every announcement in turn.
    #[default]
    Medium = 1,
    /// Interrupts other speech.
    High = 2,
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HorizontalAlignment {
    Left = 0,
    Center = 1,
    Right = 2,
    #[default]
    Stretch = 3,
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VerticalAlignment {
    Top = 0,
    Center = 1,
    Bottom = 2,
    #[default]
    Stretch = 3,
}

pub struct Button {
    element: OwnedElement,
}
element_type!(Button);

impl Button {
    pub fn new(content: &str) -> Result<Self> {
        // SAFETY: Native creation borrows the UTF-8 string synchronously.
        let raw = unsafe { ffi::zpd_winui3_button_create(ffi::StringRef::new(content)) };
        // SAFETY: A non-null result is a newly owned element wrapper.
        Ok(Self {
            element: unsafe { OwnedElement::from_raw(raw)? },
        })
    }

    pub fn set_content(&self, content: &str) -> Result<()> {
        // SAFETY: The handle is a live Button and the string borrow covers the call.
        check(unsafe {
            ffi::zpd_winui3_button_set_title(
                self.element.raw.as_ptr(),
                ffi::StringRef::new(content),
            )
        })
    }

    pub fn set_is_enabled(&self, enabled: bool) -> Result<()> {
        // SAFETY: The handle is a live Button.
        check(unsafe { ffi::zpd_winui3_button_set_enabled(self.element.raw.as_ptr(), enabled) })
    }

    pub fn set_click<F: FnMut() + 'static>(&self, callback: F) -> Result<()> {
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        // SAFETY: Native code takes ownership of one Rc strong reference.
        check(unsafe {
            ffi::zpd_winui3_button_set_click_handler(
                self.element.raw.as_ptr(),
                callback.cast(),
                invoke_unit::<F>,
                release_callback::<F>,
            )
        })
    }

    pub fn clear_click(&self) -> Result<()> {
        // SAFETY: The handle is a live Button.
        check(unsafe { ffi::zpd_winui3_button_clear_click_handler(self.element.raw.as_ptr()) })
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlignment {
    #[default]
    Center = 0,
    Left = 1,
    Right = 2,
    Justify = 3,
    DetectFromContent = 4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextWrapping {
    #[default]
    NoWrap,
    Wrap,
}

pub struct TextBlock {
    element: OwnedElement,
}
element_type!(TextBlock);

impl TextBlock {
    pub fn new(text: &str) -> Result<Self> {
        // SAFETY: Native creation borrows the UTF-8 string synchronously.
        let raw = unsafe { ffi::zpd_winui3_text_create(ffi::StringRef::new(text)) };
        // SAFETY: A non-null result is a newly owned element wrapper.
        Ok(Self {
            element: unsafe { OwnedElement::from_raw(raw)? },
        })
    }
    pub fn set_text(&self, text: &str) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_text_set_text(self.element.raw.as_ptr(), ffi::StringRef::new(text))
        })
    }
    pub fn set_text_wrapping(&self, value: TextWrapping) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_text_set_wrapping(
                self.element.raw.as_ptr(),
                value == TextWrapping::Wrap,
            )
        })
    }
    pub fn set_text_alignment(&self, value: TextAlignment) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_text_set_alignment(self.element.raw.as_ptr(), value as i32)
        })
    }
}

pub struct TextBox {
    element: OwnedElement,
}
element_type!(TextBox);

impl TextBox {
    pub fn new(text: &str) -> Result<Self> {
        // SAFETY: Native creation borrows the UTF-8 string synchronously.
        let raw = unsafe { ffi::zpd_winui3_text_field_create(ffi::StringRef::new(text)) };
        // SAFETY: A non-null result is a newly owned element wrapper.
        Ok(Self {
            element: unsafe { OwnedElement::from_raw(raw)? },
        })
    }
    pub fn set_text(&self, text: &str) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_text_field_set_value(
                self.element.raw.as_ptr(),
                ffi::StringRef::new(text),
            )
        })
    }
    pub fn text(&self) -> Result<String> {
        unsafe extern "C" fn receive(data: *const c_void, value: ffi::StringRef) {
            // SAFETY: Native code provides a valid UTF-8 buffer for this synchronous callback.
            let bytes = unsafe { std::slice::from_raw_parts(value.data, value.length) };
            // SAFETY: Native strings originate from WinRT hstrings and are encoded as UTF-8.
            unsafe {
                *data.cast_mut().cast::<String>() = String::from_utf8_unchecked(bytes.to_vec())
            };
        }
        let mut result = String::new();
        check(unsafe {
            ffi::zpd_winui3_text_field_get_value(
                self.element.raw.as_ptr(),
                std::ptr::from_mut(&mut result).cast(),
                receive,
            )
        })?;
        Ok(result)
    }
    pub fn set_placeholder_text(&self, text: &str) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_text_field_set_placeholder(
                self.element.raw.as_ptr(),
                ffi::StringRef::new(text),
            )
        })
    }
    pub fn set_is_read_only(&self, value: bool) -> Result<()> {
        check(unsafe { ffi::zpd_winui3_text_field_set_read_only(self.element.raw.as_ptr(), value) })
    }
    pub fn set_text_changed<F: FnMut(String) + 'static>(&self, callback: F) -> Result<()> {
        let callback = Rc::into_raw(Rc::new(RefCell::new(callback)));
        check(unsafe {
            ffi::zpd_winui3_text_field_set_change_handler(
                self.element.raw.as_ptr(),
                callback.cast(),
                invoke_owned_string::<F>,
                release_callback::<F>,
            )
        })
    }
    pub fn clear_text_changed(&self) -> Result<()> {
        check(unsafe { ffi::zpd_winui3_text_field_clear_change_handler(self.element.raw.as_ptr()) })
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Vertical = 0,
    Horizontal = 1,
}

pub struct StackPanel {
    element: OwnedElement,
}
element_type!(StackPanel);

impl StackPanel {
    pub fn new(orientation: Orientation, spacing: f64) -> Result<Self> {
        let raw = unsafe { ffi::zpd_winui3_stack_panel_create(orientation as i32, spacing) };
        Ok(Self {
            element: unsafe { OwnedElement::from_raw(raw)? },
        })
    }
    pub fn append(&self, child: &impl AsElement) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_panel_append(self.element.raw.as_ptr(), child.as_element().as_ptr())
        })
    }
    pub fn clear(&self) -> Result<()> {
        check(unsafe { ffi::zpd_winui3_panel_clear(self.element.raw.as_ptr()) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridLength {
    Auto,
    Pixel(f64),
    Star(f64),
}

impl GridLength {
    fn native(self) -> ffi::GridLength {
        match self {
            Self::Auto => ffi::GridLength {
                kind: 0,
                value: 0.0,
            },
            Self::Pixel(value) => ffi::GridLength { kind: 1, value },
            Self::Star(value) => ffi::GridLength { kind: 2, value },
        }
    }
}

pub struct Grid {
    element: OwnedElement,
}
element_type!(Grid);

impl Grid {
    pub fn new() -> Result<Self> {
        let raw = unsafe { ffi::zpd_winui3_grid_create() };
        Ok(Self {
            element: unsafe { OwnedElement::from_raw(raw)? },
        })
    }
    pub fn set_row_definitions(&self, values: &[GridLength]) -> Result<()> {
        let values: Vec<_> = values.iter().copied().map(GridLength::native).collect();
        check(unsafe {
            ffi::zpd_winui3_grid_set_rows(self.element.raw.as_ptr(), values.as_ptr(), values.len())
        })
    }
    pub fn set_column_definitions(&self, values: &[GridLength]) -> Result<()> {
        let values: Vec<_> = values.iter().copied().map(GridLength::native).collect();
        check(unsafe {
            ffi::zpd_winui3_grid_set_columns(
                self.element.raw.as_ptr(),
                values.as_ptr(),
                values.len(),
            )
        })
    }
    pub fn add(
        &self,
        child: &impl AsElement,
        row: i32,
        column: i32,
        row_span: i32,
        column_span: i32,
    ) -> Result<()> {
        check(unsafe {
            ffi::zpd_winui3_grid_add(
                self.element.raw.as_ptr(),
                child.as_element().as_ptr(),
                row,
                column,
                row_span,
                column_span,
            )
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuBar {
    pub items: Vec<MenuBarItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuBarItem {
    pub title: String,
    pub items: Vec<MenuFlyoutItemBase>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuFlyoutItemBase {
    Item(MenuFlyoutItem),
    SubItem(MenuFlyoutSubItem),
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuFlyoutItem {
    pub id: String,
    pub text: String,
    pub is_enabled: bool,
    pub keyboard_accelerator: Option<KeyboardAccelerator>,
    /// A standard editing action applied instead of reporting `id`.
    pub role: MenuItemRole,
}

/// Standard editing actions applied to the focused text box.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuItemRole {
    #[default]
    None = 0,
    Cut = 1,
    Copy = 2,
    Paste = 3,
    SelectAll = 4,
    Undo = 5,
    Redo = 6,
    Delete = 7,
    /// Rich text formatting applied to the focused RichEditBox.
    Bold = 8,
    Italic = 9,
    Underline = 10,
    TitleStyle = 11,
    HeadingStyle = 12,
    SubheadingStyle = 13,
    BodyStyle = 14,
    MonospacedStyle = 15,
    BulletedList = 16,
    DashedList = 17,
    NumberedList = 18,
    Checklist = 19,
}

/// An item of a window's toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarItem<'a> {
    /// Clicks report [`WindowEvent::ToolbarClicked`] with `id`.
    Button {
        id: &'a str,
        label: &'a str,
        /// A Segoe Fluent Icons glyph.
        glyph: Option<&'a str>,
        enabled: bool,
    },
    /// Edits report [`WindowEvent::ToolbarSearchChanged`].
    Search {
        value: &'a str,
        placeholder: &'a str,
    },
    /// Moves the following items to the trailing edge.
    FlexibleSpace,
}

/// A request a window reports on its own behalf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    ToolbarClicked(String),
    ToolbarSearchChanged(String),
    /// The user tried to close a window that confirms closing.
    CloseRequested,
    Undo,
    Redo,
}

impl WindowEvent {
    /// Converts a native event; other kinds belong to controls.
    ///
    /// # Safety
    /// `event.text` must point to valid UTF-8 for the duration of the call.
    unsafe fn from_native(event: &ffi::Event) -> Option<Self> {
        // SAFETY: The caller guarantees the text buffer for this synchronous call.
        let text = || unsafe { string_from_ref(event.text) };
        Some(match event.kind {
            12 => Self::ToolbarClicked(text()),
            13 => Self::ToolbarSearchChanged(text()),
            16 => Self::CloseRequested,
            17 => Self::Undo,
            18 => Self::Redo,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuFlyoutSubItem {
    pub text: String,
    pub is_enabled: bool,
    pub items: Vec<MenuFlyoutItemBase>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardAccelerator {
    pub key: String,
    pub modifiers: VirtualKeyModifiers,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtualKeyModifiers(pub u32);

impl VirtualKeyModifiers {
    pub const NONE: Self = Self(0);
    pub const CONTROL: Self = Self(1);
    pub const MENU: Self = Self(2);
    pub const SHIFT: Self = Self(4);
    pub const WINDOWS: Self = Self(8);
}

impl std::ops::BitOr for VirtualKeyModifiers {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

struct NativeMenuItem {
    raw: ffi::MenuFlyoutItem,
    _children: Vec<NativeMenuItem>,
    _child_raw: Vec<ffi::MenuFlyoutItem>,
}

impl NativeMenuItem {
    fn new(source: &MenuFlyoutItemBase) -> Self {
        let (kind, id, title, enabled, accelerator, sources): (
            i32,
            &str,
            &str,
            bool,
            Option<&KeyboardAccelerator>,
            &[_],
        ) = match source {
            MenuFlyoutItemBase::Item(item) => (
                0,
                &item.id,
                &item.text,
                item.is_enabled,
                item.keyboard_accelerator.as_ref(),
                &[],
            ),
            MenuFlyoutItemBase::SubItem(item) => {
                (1, "", &item.text, item.is_enabled, None, &item.items)
            }
            MenuFlyoutItemBase::Separator => (2, "", "", true, None, &[]),
        };
        let children: Vec<_> = sources.iter().map(Self::new).collect();
        let child_raw: Vec<_> = children.iter().map(|child| child.raw).collect();
        let (key, modifiers) =
            accelerator.map_or(("", 0), |value| (value.key.as_str(), value.modifiers.0));
        let raw = ffi::MenuFlyoutItem {
            kind,
            id: ffi::StringRef::new(id),
            title: ffi::StringRef::new(title),
            key: ffi::StringRef::new(key),
            modifiers,
            enabled,
            role: match source {
                MenuFlyoutItemBase::Item(item) => item.role as i32,
                _ => MenuItemRole::None as i32,
            },
            children: child_raw.as_ptr(),
            children_length: child_raw.len(),
        };
        Self {
            raw,
            _children: children,
            _child_raw: child_raw,
        }
    }
}

struct NativeMenuBar {
    _items: Vec<Vec<NativeMenuItem>>,
    _item_raw: Vec<Vec<ffi::MenuFlyoutItem>>,
    raw: Vec<ffi::MenuBarItem>,
}

impl NativeMenuBar {
    fn new(source: &MenuBar) -> Self {
        let items: Vec<Vec<_>> = source
            .items
            .iter()
            .map(|menu| menu.items.iter().map(NativeMenuItem::new).collect())
            .collect();
        let item_raw: Vec<Vec<_>> = items
            .iter()
            .map(|items| items.iter().map(|item| item.raw).collect())
            .collect();
        let raw = source
            .items
            .iter()
            .zip(&item_raw)
            .map(|(menu, items)| ffi::MenuBarItem {
                title: ffi::StringRef::new(&menu.title),
                items: items.as_ptr(),
                items_length: items.len(),
            })
            .collect();
        Self {
            _items: items,
            _item_raw: item_raw,
            raw,
        }
    }
}

/// Copies a native UTF-8 string.
///
/// # Safety
/// `value` must point to `length` readable bytes for the duration of the call.
unsafe fn string_from_ref(value: ffi::StringRef) -> String {
    if value.length == 0 {
        return String::new();
    }
    // SAFETY: The caller guarantees the buffer; WinRT strings convert to valid UTF-8.
    let bytes = unsafe { std::slice::from_raw_parts(value.data, value.length) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe fn clone_callback<F>(data: *const c_void) -> Rc<RefCell<F>> {
    let pointer = data.cast::<RefCell<F>>();
    // SAFETY: Native code owns one strong reference while the callback is installed.
    unsafe { Rc::increment_strong_count(pointer) };
    // SAFETY: The increment above created the returned strong reference.
    unsafe { Rc::from_raw(pointer) }
}

unsafe extern "C" fn invoke_unit<F: FnMut()>(data: *const c_void) {
    abort_on_panic(|| {
        // SAFETY: This callback was installed with an Rc-backed state of type F.
        let callback = unsafe { clone_callback::<F>(data) };
        callback
            .try_borrow_mut()
            .unwrap_or_else(|_| std::process::abort())();
    });
}

unsafe extern "C" fn invoke_string<F: FnMut(&str)>(data: *const c_void, value: ffi::StringRef) {
    abort_on_panic(|| {
        // SAFETY: Native code supplies a valid UTF-8 buffer for this synchronous call.
        let value = unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(value.data, value.length))
        };
        // SAFETY: This callback was installed with an Rc-backed state of type F.
        let callback = unsafe { clone_callback::<F>(data) };
        callback
            .try_borrow_mut()
            .unwrap_or_else(|_| std::process::abort())(value);
    });
}

unsafe extern "C" fn invoke_owned_string<F: FnMut(String)>(
    data: *const c_void,
    value: ffi::StringRef,
) {
    abort_on_panic(|| {
        // SAFETY: Native code supplies a valid UTF-8 buffer for this synchronous call.
        let bytes = unsafe { std::slice::from_raw_parts(value.data, value.length) };
        // SAFETY: Native strings originate from WinRT hstrings and are UTF-8 encoded.
        let value = unsafe { String::from_utf8_unchecked(bytes.to_vec()) };
        // SAFETY: This callback was installed with an Rc-backed state of type F.
        let callback = unsafe { clone_callback::<F>(data) };
        callback
            .try_borrow_mut()
            .unwrap_or_else(|_| std::process::abort())(value);
    });
}

unsafe extern "C" fn release_callback<F>(data: *const c_void) {
    if !data.is_null() {
        // SAFETY: This consumes the native owner's one Rc strong reference.
        unsafe { drop(Rc::from_raw(data.cast::<RefCell<F>>())) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn application_ownership_is_unique_and_released_on_drop() {
        // Verifies one Application token owns process-wide startup permission at a time.
        let application = Application::new().unwrap();
        assert_eq!(
            Application::new().err(),
            Some(ApplicationCreateError::AlreadyCreated)
        );
        drop(application);
        assert!(Application::new().is_ok());
    }

    #[test]
    fn grid_lengths_preserve_winui_kinds_and_values() {
        // Verifies Rust GridLength variants use the native Auto, Pixel, and Star wire contract.
        assert_eq!(GridLength::Auto.native().kind, 0);
        assert_eq!(GridLength::Pixel(12.0).native().value, 12.0);
        assert_eq!(GridLength::Star(2.0).native().kind, 2);
    }

    #[test]
    fn nested_menu_keeps_child_storage_alive() {
        // Verifies recursive menu pointers refer to storage owned for the complete FFI call.
        let menu = MenuBar {
            items: vec![MenuBarItem {
                title: "File".into(),
                items: vec![MenuFlyoutItemBase::SubItem(MenuFlyoutSubItem {
                    text: "Open recent".into(),
                    is_enabled: true,
                    items: vec![MenuFlyoutItemBase::Item(MenuFlyoutItem {
                        id: "open".into(),
                        text: "Open".into(),
                        is_enabled: true,
                        keyboard_accelerator: None,
                        role: MenuItemRole::None,
                    })],
                })],
            }],
        };
        let native = NativeMenuBar::new(&menu);
        assert_eq!(native.raw.len(), 1);
        assert_eq!(native._item_raw[0][0].children_length, 1);
        assert!(!native._item_raw[0][0].children.is_null());
    }

    #[test]
    fn modifier_flags_compose_without_losing_bits() {
        // Verifies WinUI keyboard modifier flags can be combined for accelerators.
        let value = VirtualKeyModifiers::CONTROL | VirtualKeyModifiers::SHIFT;
        assert_eq!(value.0, 5);
    }

    #[test]
    fn native_dispatcher_releases_a_rejected_task() {
        // Verifies the C++ boundary releases task ownership when no dispatcher can enqueue it.
        struct Probe(Arc<AtomicUsize>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        unsafe extern "C" fn invoke(_: *const c_void) {}
        unsafe extern "C" fn release(data: *const c_void) {
            // SAFETY: The test transfers exactly one Box to the native rejection path.
            unsafe { drop(Box::from_raw(data.cast_mut().cast::<Probe>())) };
        }

        let drops = Arc::new(AtomicUsize::new(0));
        let probe = Box::into_raw(Box::new(Probe(drops.clone())));
        // SAFETY: A null dispatcher is an intentional rejected-enqueue test case.
        let accepted = unsafe {
            ffi::zpd_winui3_dispatcher_try_enqueue(
                std::ptr::null(),
                0,
                probe.cast(),
                invoke,
                release,
            )
        };
        assert!(!accepted);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
}
