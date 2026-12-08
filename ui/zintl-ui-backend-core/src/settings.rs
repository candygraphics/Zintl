//! Values kept across launches, where window frames are saved.

use std::cell::RefCell;
use std::collections::HashMap;

/// The platform store a backend gives to [`crate::Context::settings`].
pub trait SettingsAccess {
    /// Returns the number saved under `name`, or `None` when there is none.
    fn number(&self, name: &str) -> Option<f64>;

    /// Saves `value` under `name`.
    fn set_number(&self, name: &str, value: f64);
}

/// Numbers the app keeps across launches, such as a divider position.
///
/// They live where `Window::autosave` keeps window frames: the user
/// defaults on macOS and the registry on Windows.
///
/// ```ignore
/// let zoom = cx.settings().number("app.zoom").unwrap_or(1.0);
/// cx.settings().set_number("app.zoom", 2.0);
/// ```
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    access: &'a dyn SettingsAccess,
}

impl<'a> Settings<'a> {
    pub(crate) fn new(access: &'a dyn SettingsAccess) -> Self {
        Self { access }
    }

    /// Returns the number saved under `name`, or `None` when there is none.
    pub fn number(&self, name: &str) -> Option<f64> {
        self.access.number(name)
    }

    /// Saves `value` under `name`, replacing any earlier value.
    pub fn set_number(&self, name: &str, value: f64) {
        self.access.set_number(name, value);
    }
}

/// Settings kept in memory, so tests do not touch the user's.
#[derive(Debug, Default)]
pub struct MemorySettings {
    numbers: RefCell<HashMap<String, f64>>,
}

impl SettingsAccess for MemorySettings {
    fn number(&self, name: &str) -> Option<f64> {
        self.numbers.borrow().get(name).copied()
    }

    fn set_number(&self, name: &str, value: f64) {
        self.numbers.borrow_mut().insert(name.to_owned(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_settings_keep_numbers_by_name() {
        // Verifies in-memory settings start empty and return the last number saved under each name.
        let memory = MemorySettings::default();
        let settings = Settings::new(&memory);
        assert_eq!(settings.number("width"), None);

        settings.set_number("width", 200.0);
        settings.set_number("width", 260.0);
        settings.set_number("height", 80.0);
        assert_eq!(settings.number("width"), Some(260.0));
        assert_eq!(settings.number("height"), Some(80.0));
    }
}
