use std::cell::RefCell;
use std::sync::Arc;

use zintl_ui::element::IntoElement;
use zintl_ui::store::{Store, Trigger};
use zintl_ui::view::{Context as ContextTrait, StoreContext, StoreWatcher};

use crate::{
    Announcement, AnnouncementPriority, Announcements, Clipboard, ClipboardAccess, MainTaskSender,
    Settings, SettingsAccess,
};

/// Gives views access to Stores and to the platform main thread.
pub struct Context<'a> {
    store_context: StoreContext<'a>,
    perform_main: Option<Arc<MainTaskSender>>,
    clipboard: &'a dyn ClipboardAccess,
    settings: &'a dyn SettingsAccess,
}

impl<'a> Context<'a> {
    #[doc(hidden)]
    pub fn new(
        store_context: StoreContext<'a>,
        perform_main: Option<Arc<MainTaskSender>>,
        clipboard: &'a dyn ClipboardAccess,
        settings: &'a dyn SettingsAccess,
    ) -> Self {
        Self {
            store_context,
            perform_main,
            clipboard,
            settings,
        }
    }

    /// Reads and writes plain text on the system clipboard.
    ///
    /// The test harness keeps its own clipboard, so tests leave the user's alone.
    pub fn clipboard(&self) -> Clipboard<'a> {
        Clipboard::new(self.clipboard)
    }

    /// Reads and writes numbers the app keeps across launches.
    ///
    /// The test harness keeps its own settings, so tests leave the user's alone.
    pub fn settings(&self) -> Settings<'a> {
        Settings::new(self.settings)
    }

    /// Queues a task for execution on the platform main thread.
    ///
    /// # Panics
    /// Panics when the active backend has no main-thread sender or its message
    /// loop no longer accepts work.
    pub fn perform_main(&self, task: impl FnOnce() + Send + 'static) {
        assert!(
            self.main_sender()(Box::new(task)),
            "the main-thread message loop is closed"
        );
    }

    /// Returns a handle that writes `store` from any thread.
    ///
    /// # Panics
    /// Panics when the active backend has no main-thread sender.
    pub fn sender<T: Send + 'static>(&self, store: Store<T>) -> StoreSender<T> {
        StoreSender {
            store,
            sender: self.main_sender().clone(),
        }
    }

    /// Asks assistive apps such as VoiceOver to speak `text`, for example after
    /// a change that happened away from the focused view.
    ///
    /// Backends post it after the views it caused have rendered.
    pub fn announce(&self, text: impl Into<String>, priority: AnnouncementPriority) {
        Announcements::push(Announcement {
            text: text.into(),
            priority,
        });
    }

    fn main_sender(&self) -> &Arc<MainTaskSender> {
        self.perform_main
            .as_ref()
            .expect("the active backend does not provide a main-thread sender")
    }

    pub fn store<T: 'static>(&mut self, value: T) -> Store<T> {
        self.store_context.store(value)
    }

    pub fn get<T: 'static>(&self, store: Store<T>) -> &T {
        self.store_context.get(store)
    }

    /// Returns how many times `store` has been written, even with an equal value.
    pub fn revision<T: 'static>(&self, store: Store<T>) -> u64 {
        self.store_context.revision(store)
    }

    /// Creates a [`Trigger`] that has not fired; call it from `View::init`.
    pub fn trigger<T: 'static>(&mut self) -> Trigger<T> {
        self.store_context.trigger()
    }

    /// Runs `trigger` once with `value`, even when it last fired with an equal value.
    pub fn fire<T: 'static>(&mut self, trigger: Trigger<T>, value: T) {
        self.store_context.fire(trigger, value)
    }

    pub fn watch<T, F, E>(&self, store: Store<T>, render: F) -> StoreWatcher<T, F, E>
    where
        T: 'static,
        F: Fn(&T) -> E + 'static,
        E: IntoElement + 'static,
    {
        self.store_context.watch(store, render)
    }

    pub fn update<T: 'static, U>(
        &mut self,
        store: Store<T>,
        update: impl FnOnce(&mut T) -> U,
    ) -> U {
        self.store_context.update(store, update)
    }
}

impl<'a> ContextTrait<'a> for Context<'a> {
    fn store_context<'context>(&'context self) -> &'context StoreContext<'a> {
        &self.store_context
    }

    fn store_context_mut<'context>(&'context mut self) -> &'context mut StoreContext<'a> {
        &mut self.store_context
    }
}

/// A Store update queued from another thread.
pub type StoreUpdate = Box<dyn for<'a> FnOnce(&mut Context<'a>)>;

thread_local! {
    static STORE_UPDATES: RefCell<Vec<StoreUpdate>> = const { RefCell::new(Vec::new()) };
}

/// Writes a Store from any thread; the write applies on the main thread.
///
/// Backends apply queued writes with [`StoreUpdates::take`] after
/// running main-thread tasks, then render the views that read the Store.
pub struct StoreSender<T: 'static> {
    store: Store<T>,
    sender: Arc<MainTaskSender>,
}

impl<T: 'static> Clone for StoreSender<T> {
    fn clone(&self) -> Self {
        Self {
            store: self.store,
            sender: self.sender.clone(),
        }
    }
}

impl<T: Send + 'static> StoreSender<T> {
    /// Queues replacing the value; returns `false` when the main thread no longer accepts work.
    pub fn set(&self, value: T) -> bool {
        self.update(move |current| *current = value)
    }

    /// Queues `update` to run on the value on the main thread.
    pub fn update(&self, update: impl FnOnce(&mut T) + Send + 'static) -> bool {
        let store = self.store;
        (self.sender)(Box::new(move || {
            STORE_UPDATES.with(|updates| {
                updates
                    .borrow_mut()
                    .push(Box::new(move |cx: &mut Context<'_>| {
                        cx.update(store, update)
                    }))
            });
        }))
    }
}

/// The Store writes [`StoreSender`]s queued to this thread.
pub struct StoreUpdates;

impl StoreUpdates {
    /// Removes the queued writes, oldest first.
    pub fn take() -> Vec<StoreUpdate> {
        STORE_UPDATES.with(|updates| std::mem::take(&mut *updates.borrow_mut()))
    }
}
