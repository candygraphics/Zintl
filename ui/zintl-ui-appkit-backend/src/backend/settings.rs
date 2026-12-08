use zintl_ui_backend_core::SettingsAccess;
use zpd_appkit::ui::UserDefaults;

/// The standard user defaults, where window frames are saved too.
pub(super) struct SystemSettings;

impl SettingsAccess for SystemSettings {
    fn number(&self, name: &str) -> Option<f64> {
        UserDefaults::number(name)
    }

    fn set_number(&self, name: &str, value: f64) {
        UserDefaults::set_number(name, value);
    }
}
