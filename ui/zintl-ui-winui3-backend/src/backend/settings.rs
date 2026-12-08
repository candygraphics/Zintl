use zintl_ui_backend_core::SettingsAccess;
use zpd_winui3::Settings;

/// The app's registry key, where window placements are saved too.
pub(super) struct SystemSettings;

impl SettingsAccess for SystemSettings {
    fn number(&self, name: &str) -> Option<f64> {
        Settings::number(name).ok().flatten()
    }

    fn set_number(&self, name: &str, value: f64) {
        let _ = Settings::set_number(name, value);
    }
}
