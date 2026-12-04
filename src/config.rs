use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Wie die Farbe im Panel bestimmt wird.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    /// Klare Stufen: kritisch / niedrig / normal / lädt / gedrosselt.
    #[default]
    Status,
    /// Feiner Farbverlauf über den Prozentwert.
    Gradient,
    /// Monochrom – Farbe trägt keine Information (A11y-Badges übernehmen sie).
    Mono,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub show_percentage: bool,
    pub color_mode: ColorMode,
    pub warnings_enabled: bool,
    /// Eigene "niedrig"/"kritisch"-Meldungen. Standardmäßig aus, weil COSMIC
    /// (cosmic-settings-daemon) bereits selbst vor leerem Akku warnt.
    pub charge_warnings: bool,
    pub warn_low: u32,
    pub warn_critical: u32,
    pub warning_cooldown_min: u64,
    /// "Einmalig 100 %" läuft; die Begrenzung muss danach wieder an.
    pub full_once: bool,
    /// Farbzustand zusätzlich als Text/Symbol ausgeben (A11y).
    pub a11y_badges: bool,
    /// High-Contrast: keine Verläufe, klare Farben und Rahmen.
    pub a11y_high_contrast: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            show_percentage: true,
            color_mode: ColorMode::Status,
            warnings_enabled: true,
            charge_warnings: false,
            warn_low: 20,
            warn_critical: 10,
            warning_cooldown_min: 5,
            full_once: false,
            a11y_badges: true,
            a11y_high_contrast: false,
        }
    }
}

impl Config {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("battery-status").join("config.toml"))
    }

    /// Beim Start: eine unlesbare Datei wird als `.bak` gesichert, bevor
    /// Standardwerte sie ersetzen können.
    pub fn load() -> Self {
        Self::try_load().unwrap_or_else(|| {
            if let Some(path) = Self::config_path()
                && path.exists()
            {
                tracing::warn!("Konfiguration unlesbar, Sicherung als config.toml.bak");
                let _ = std::fs::copy(&path, path.with_extension("toml.bak"));
            }
            Self::default()
        })
    }

    pub fn try_load() -> Option<Self> {
        let contents = std::fs::read_to_string(Self::config_path()?).ok()?;
        let mut config: Self = toml::from_str(&contents).ok()?;
        config.sanitize();
        Some(config)
    }

    /// Atomar, damit der Datei-Watcher nie eine halbe Datei liest.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path().ok_or("Kein Konfigurationsverzeichnis gefunden")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let contents = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, contents).map_err(|e| e.to_string())?;
        std::fs::rename(tmp, path).map_err(|e| e.to_string())
    }

    /// Lesen, ändern, speichern. Applet und Fenster schreiben dieselbe Datei;
    /// so überschreibt keiner veraltete Werte des anderen.
    pub fn update(change: impl FnOnce(&mut Self)) -> Self {
        let mut config = Self::load();
        change(&mut config);
        config.persist();
        config
    }

    pub fn sanitize(&mut self) {
        self.warn_critical = self.warn_critical.min(100);
        self.warn_low = self.warn_low.min(100).max(self.warn_critical);
    }

    pub fn persist(&self) {
        if let Err(e) = self.save() {
            tracing::warn!("Konfiguration konnte nicht gespeichert werden: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_requested_behaviour() {
        let c = Config::default();
        assert!(c.show_percentage);
        assert!(!c.full_once);
        assert!(c.a11y_badges);
    }

    #[test]
    fn sanitize_keeps_warning_order() {
        let mut c = Config {
            warn_low: 5,
            warn_critical: 15,
            ..Default::default()
        };
        c.sanitize();
        assert!(c.warn_low >= c.warn_critical);
    }

    #[test]
    fn charge_warnings_off_for_existing_configs() {
        let c: Config = toml::from_str("warnings_enabled = true").unwrap();
        assert!(c.warnings_enabled);
        assert!(!c.charge_warnings);
    }

    #[test]
    fn old_config_with_threshold_fields_still_loads() {
        let c: Config =
            toml::from_str("charge_start = 70\ncharge_mode = \"limited\"\nshow_percentage = false")
                .unwrap();
        assert!(!c.show_percentage);
    }
}
