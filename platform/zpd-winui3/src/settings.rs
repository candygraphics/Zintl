//! Numbers in the app's registry key.

use crate::{Result, check, ffi};

/// The app's registry key, where window placements are saved too.
pub struct Settings;

impl Settings {
    /// Returns the number saved under `name`, or `None` when there is none.
    pub fn number(name: &str) -> Result<Option<f64>> {
        let (mut value, mut found) = (0.0, false);
        // SAFETY: The string reference is valid for the call, which writes both outputs before returning.
        check(unsafe {
            ffi::zpd_winui3_settings_get_number(ffi::StringRef::new(name), &mut value, &mut found)
        })?;
        Ok(found.then_some(value))
    }

    /// Saves `value` under `name`.
    pub fn set_number(name: &str, value: f64) -> Result<()> {
        // SAFETY: The string reference is valid for the call, which copies it.
        check(unsafe { ffi::zpd_winui3_settings_set_number(ffi::StringRef::new(name), value) })
    }
}
