//! Numbers in the standard user defaults.

use zpd_objc::Id;

use crate::native;

/// `NSUserDefaults.standardUserDefaults`, where window frames are saved too.
///
/// Call it on the main thread.
pub struct UserDefaults;

impl UserDefaults {
    /// Returns the number saved under `key`, or `None` when there is none.
    pub fn number(key: &str) -> Option<f64> {
        let key = native::nsstring(key);
        // SAFETY: The standard defaults are live; `objectForKey:` returns nil or an
        // autoreleased object, and only an NSNumber is asked for its double value.
        unsafe {
            let defaults = Self::standard();
            let value = zpd_objc::msg_send!(defaults, zpd_objc::sel!("objectForKey:"), ((key.as_ptr()): Id) => Id);
            let is_number = !value.is_null()
                && zpd_objc::msg_send!(value, zpd_objc::sel!("isKindOfClass:"), ((zpd_objc::class!("NSNumber")): zpd_objc::Class) => bool);
            is_number.then(|| zpd_objc::msg_send!(value, zpd_objc::sel!("doubleValue"), () => f64))
        }
    }

    /// Saves `value` under `key`.
    pub fn set_number(key: &str, value: f64) {
        let key = native::nsstring(key);
        // SAFETY: The standard defaults are live and copy the key.
        unsafe {
            zpd_objc::msg_send!(Self::standard(), zpd_objc::sel!("setDouble:forKey:"), ((value): f64, (key.as_ptr()): Id) => ());
        }
    }

    /// Returns the shared standard defaults.
    ///
    /// # Safety
    /// Call it on the main thread; the defaults object is not retained.
    unsafe fn standard() -> Id {
        // SAFETY: Guaranteed by the caller; the class method takes no arguments.
        unsafe {
            zpd_objc::msg_send!(zpd_objc::class!("NSUserDefaults"), zpd_objc::sel!("standardUserDefaults"), () => Id)
        }
    }
}
