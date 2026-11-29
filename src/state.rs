//! Reine Zustandslogik: keine D-Bus-, UI- oder Datei-Abhängigkeiten.
//! Alles hier ist deterministisch und unit-testbar.

use std::time::{Duration, Instant};

use crate::config::ColorMode;

/// UPower `Device.State`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChargeState {
    #[default]
    Unknown,
    Charging,
    Discharging,
    Empty,
    Full,
    PendingCharge,
    PendingDischarge,
}

impl From<u32> for ChargeState {
    fn from(value: u32) -> Self {
        match value {
            1 => Self::Charging,
            2 => Self::Discharging,
            3 => Self::Empty,
            4 => Self::Full,
            5 => Self::PendingCharge,
            6 => Self::PendingDischarge,
            _ => Self::Unknown,
        }
    }
}

/// Ladebegrenzung, wie UPower sie meldet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChargeLimit {
    pub enabled: bool,
    pub start: u32,
    pub end: u32,
}

/// Momentaner Batteriesnapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatterySnapshot {
    pub available: bool,
    pub percent: f64,
    pub state: ChargeState,
    pub plugged_in: bool,
    /// `None`: Hardware unterstützt keine Begrenzung.
    pub limit: Option<ChargeLimit>,
    pub time_to_empty: i64,
    pub time_to_full: i64,
    pub energy: f64,
    pub energy_rate: f64,
    pub energy_full: f64,
    pub energy_full_design: f64,
    pub cycle_count: u32,
}

impl BatterySnapshot {
    pub fn unavailable() -> Self {
        Self::default()
    }

    pub fn limit_enabled(&self) -> bool {
        self.limit.is_some_and(|l| l.enabled)
    }

    pub fn health(&self) -> Option<BatteryHealth> {
        if !self.available || self.energy_full_design <= 0.0 || self.energy_full <= 0.0 {
            return None;
        }
        let capacity = (self.energy_full / self.energy_full_design * 100.0).clamp(0.0, 100.0);
        Some(BatteryHealth {
            cycle_count: self.cycle_count,
            capacity_percent: capacity,
            energy_full: self.energy_full,
            design_energy: self.energy_full_design,
        })
    }
}

/// Akku-Gesundheit aus UPower-Werten.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryHealth {
    pub cycle_count: u32,
    pub capacity_percent: f64,
    pub energy_full: f64,
    pub design_energy: f64,
}

impl BatteryHealth {
    /// Bewertung für die Anzeige. " unbekannt" wird bei fehlenden Daten vermieden.
    pub fn grade(&self) -> HealthGrade {
        if self.capacity_percent >= 90.0 {
            HealthGrade::Good
        } else if self.capacity_percent >= 75.0 {
            HealthGrade::Fair
        } else {
            HealthGrade::Poor
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthGrade {
    Good,
    Fair,
    Poor,
}

/// Warnstufe mit Hysterese, damit es an der Grenze nicht flackert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WarnLevel {
    #[default]
    None,
    Low,
    Critical,
}

pub fn warn_level(percent: f64, previous: WarnLevel, low: u32, critical: u32) -> WarnLevel {
    if !percent.is_finite() {
        return WarnLevel::None;
    }
    let critical = critical as f64;
    let low = low as f64;
    let entering_critical = percent < critical;
    let leaving_critical = percent >= critical + 2.0;
    let entering_low = percent < low;
    let leaving_low = percent >= low + 2.0;

    match previous {
        WarnLevel::Critical if !entering_critical && !leaving_critical => WarnLevel::Critical,
        WarnLevel::Critical if !entering_critical && leaving_critical && !entering_low => {
            WarnLevel::None
        }
        WarnLevel::Critical => WarnLevel::Low,
        WarnLevel::Low if entering_critical => WarnLevel::Critical,
        WarnLevel::Low if !entering_low && !leaving_low => WarnLevel::Low,
        WarnLevel::Low if leaving_low => WarnLevel::None,
        WarnLevel::Low => WarnLevel::Low,
        WarnLevel::None if entering_critical => WarnLevel::Critical,
        WarnLevel::None if entering_low => WarnLevel::Low,
        WarnLevel::None => WarnLevel::None,
    }
}

/// Sichtbarer Status des Panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    NoBattery,
    Critical,
    Low,
    Charging,
    Limited,
    FullOnce,
    Uncapped,
    Normal,
}

pub fn status_kind(snapshot: &BatterySnapshot, warn: WarnLevel, full_once: bool) -> StatusKind {
    if !snapshot.available {
        return StatusKind::NoBattery;
    }
    match warn {
        WarnLevel::Critical => return StatusKind::Critical,
        WarnLevel::Low => return StatusKind::Low,
        WarnLevel::None => {}
    }
    if full_once {
        return StatusKind::FullOnce;
    }
    let charging = snapshot.state == ChargeState::Charging;
    // An der Grenze meldet UPower "pending charge" statt "charging".
    if snapshot.plugged_in
        && snapshot.limit_enabled()
        && (charging || snapshot.state == ChargeState::PendingCharge)
    {
        return StatusKind::Limited;
    }
    if charging {
        return match snapshot.limit {
            Some(l) if !l.enabled => StatusKind::Uncapped,
            _ => StatusKind::Charging,
        };
    }
    StatusKind::Normal
}

/// A11y: Text-Badge, damit Farbe nie die einzige Information ist.
/// Der Grenzwert ist dynamisch, damit freie Schwellen korrekt angezeigt werden.
pub fn status_badge(kind: StatusKind, limit: u32) -> String {
    match kind {
        StatusKind::NoBattery => "—".to_string(),
        StatusKind::Critical | StatusKind::Low => "!".to_string(),
        StatusKind::Charging => "↯".to_string(),
        StatusKind::Limited => limit.to_string(),
        StatusKind::FullOnce => "100".to_string(),
        StatusKind::Uncapped => "∞".to_string(),
        StatusKind::Normal => String::new(),
    }
}

/// Farbe des Status. Wird in der UI in eine Theme-Farbe übersetzt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayColor {
    Danger,
    Warning,
    Success,
    Accent,
    Purple,
    Muted,
}

pub fn display_color(
    kind: StatusKind,
    percent: f64,
    mode: ColorMode,
    high_contrast: bool,
    low: u32,
    critical: u32,
) -> DisplayColor {
    if high_contrast || mode == ColorMode::Mono {
        return match kind {
            StatusKind::Critical | StatusKind::Low => DisplayColor::Danger,
            StatusKind::FullOnce => DisplayColor::Purple,
            StatusKind::NoBattery => DisplayColor::Muted,
            _ => DisplayColor::Success,
        };
    }

    // Verlauf folgt den konfigurierten Warnschwellen statt hartcodierter Werte.
    let low = low as f64;
    let critical = critical as f64;
    let mid = low + (100.0 - low) / 2.0;
    let gradient = if percent < critical {
        DisplayColor::Danger
    } else if percent < low {
        DisplayColor::Warning
    } else if percent < mid {
        DisplayColor::Success
    } else {
        DisplayColor::Accent
    };

    match kind {
        StatusKind::NoBattery => DisplayColor::Muted,
        StatusKind::Critical => DisplayColor::Danger,
        StatusKind::Low => DisplayColor::Warning,
        StatusKind::FullOnce => DisplayColor::Purple,
        StatusKind::Limited | StatusKind::Charging | StatusKind::Uncapped
            if mode == ColorMode::Gradient =>
        {
            gradient
        }
        StatusKind::Charging | StatusKind::Uncapped => DisplayColor::Accent,
        StatusKind::Limited => DisplayColor::Success,
        StatusKind::Normal if mode == ColorMode::Gradient => gradient,
        StatusKind::Normal => DisplayColor::Success,
    }
}

/// Laufender Schreibvorgang. Es gibt immer höchstens einen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    SetLimit(bool),
    StartFullOnce,
    EndFullOnce { reached: bool },
}

impl Write {
    /// Wert für `EnableChargeThreshold`.
    pub fn limit_enabled(self) -> bool {
        match self {
            Self::SetLimit(enabled) => enabled,
            Self::StartFullOnce => false,
            Self::EndFullOnce { .. } => true,
        }
    }
}

/// Steuert die Ladebegrenzung und "einmalig auf 100 %". Jede Methode, die
/// `Some(write)` liefert, erwartet danach genau ein `finished`.
#[derive(Debug, Clone, Default)]
pub struct ChargeControl {
    /// Wird persistiert, damit der Modus einen Neustart überlebt.
    pub full_once: bool,
    pub pending: Option<Write>,
    /// Verhindert, dass ein fehlgeschlagenes Wiedereinschalten alle 2 s wiederholt wird.
    pub restore_failed: bool,
}

impl ChargeControl {
    fn begin(&mut self, write: Write) -> Option<Write> {
        if self.pending.is_some() {
            return None;
        }
        self.pending = Some(write);
        Some(write)
    }

    pub fn set_limit(&mut self, enabled: bool) -> Option<Write> {
        self.begin(Write::SetLimit(enabled))
    }

    pub fn start_full_once(&mut self, snapshot: &BatterySnapshot) -> Option<Write> {
        if self.full_once || !snapshot.limit_enabled() {
            return None;
        }
        let write = self.begin(Write::StartFullOnce)?;
        self.full_once = true;
        self.restore_failed = false;
        Some(write)
    }

    pub fn cancel_full_once(&mut self) -> Option<Write> {
        if !self.full_once {
            return None;
        }
        self.begin(Write::EndFullOnce { reached: false })
    }

    /// Wertet einen neuen Messwert aus. `previous` ist der letzte gültige.
    pub fn observe(
        &mut self,
        previous: Option<&BatterySnapshot>,
        current: &BatterySnapshot,
    ) -> Option<Write> {
        if !self.full_once || self.pending.is_some() || !current.available {
            return None;
        }
        let limit = current.limit?;
        if limit.enabled {
            // Beim Start oder nach "aus -> an" von außen: Modus ist hinfällig.
            // Ein veralteter Messwert direkt nach dem Start ändert nichts.
            if previous.is_none_or(|p| !p.limit_enabled()) {
                self.full_once = false;
            }
            return None;
        }
        // 99 %, weil manche Akkus nie exakt 100 melden.
        let reached = current.percent >= 99.0
            || (current.state == ChargeState::Full && current.percent >= 95.0);
        let unplugged = previous.is_some_and(|p| p.plugged_in) && !current.plugged_in;
        if self.restore_failed || !(reached || unplugged) {
            return None;
        }
        self.begin(Write::EndFullOnce { reached })
    }

    /// Schließt den laufenden Schreibvorgang ab. `true`: "100 % erreicht" melden.
    pub fn finished(&mut self, success: bool) -> bool {
        match (self.pending.take(), success) {
            (Some(Write::SetLimit(_)), true) => self.full_once = false,
            (Some(Write::StartFullOnce), false) => self.full_once = false,
            (Some(Write::EndFullOnce { reached }), true) => {
                self.full_once = false;
                self.restore_failed = false;
                return reached;
            }
            (Some(Write::EndFullOnce { .. }), false) => self.restore_failed = true,
            _ => {}
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Low,
    Critical,
    LimitReached,
}

/// Entscheidet, wann gewarnt wird.
#[derive(Debug, Clone, Default)]
pub struct Warner {
    pub level: WarnLevel,
    last_low: Option<Instant>,
}

impl Warner {
    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        &mut self,
        previous: Option<&BatterySnapshot>,
        current: &BatterySnapshot,
        full_once: bool,
        (low, critical): (u32, u32),
        cooldown: Duration,
        enabled: bool,
        now: Instant,
    ) -> Option<Alert> {
        if !current.available {
            return None;
        }
        if current.plugged_in {
            // Am Netzteil gibt es keine "bitte laden"-Warnungen.
            self.level = WarnLevel::None;
            let end = f64::from(current.limit.filter(|l| l.enabled)?.end);
            let crossed = previous.is_some_and(|p| p.percent < end) && current.percent >= end;
            return (enabled && !full_once && crossed).then_some(Alert::LimitReached);
        }
        let old = self.level;
        self.level = warn_level(current.percent, old, low, critical);
        if !enabled || self.level == old {
            return None;
        }
        match self.level {
            // Kritisch wird nie durch den Cooldown unterdrückt.
            WarnLevel::Critical => Some(Alert::Critical),
            WarnLevel::Low
                if old == WarnLevel::None
                    && self
                        .last_low
                        .is_none_or(|last| now.duration_since(last) >= cooldown) =>
            {
                self.last_low = Some(now);
                Some(Alert::Low)
            }
            _ => None,
        }
    }
}

pub fn format_duration(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let mins = secs / 60;
    if mins >= 60 {
        format!("{}:{:02} h", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(percent: f64, state: ChargeState) -> BatterySnapshot {
        BatterySnapshot {
            available: true,
            percent,
            state,
            energy_full: 55.0,
            energy_full_design: 60.0,
            cycle_count: 312,
            ..Default::default()
        }
    }

    #[test]
    fn warn_level_uses_hysteresis() {
        assert_eq!(warn_level(19.0, WarnLevel::None, 20, 10), WarnLevel::Low);
        assert_eq!(warn_level(21.0, WarnLevel::Low, 20, 10), WarnLevel::Low);
        assert_eq!(warn_level(22.0, WarnLevel::Low, 20, 10), WarnLevel::None);
        assert_eq!(warn_level(9.0, WarnLevel::Low, 20, 10), WarnLevel::Critical);
        assert_eq!(
            warn_level(11.0, WarnLevel::Critical, 20, 10),
            WarnLevel::Critical
        );
    }

    fn limit(enabled: bool) -> Option<ChargeLimit> {
        Some(ChargeLimit {
            enabled,
            start: 75,
            end: 80,
        })
    }

    fn plugged(percent: f64, enabled: bool) -> BatterySnapshot {
        BatterySnapshot {
            plugged_in: true,
            limit: limit(enabled),
            ..snap(percent, ChargeState::Charging)
        }
    }

    fn warn(
        w: &mut Warner,
        prev: Option<&BatterySnapshot>,
        cur: &BatterySnapshot,
    ) -> Option<Alert> {
        w.observe(
            prev,
            cur,
            false,
            (20, 10),
            Duration::from_secs(300),
            true,
            Instant::now(),
        )
    }

    #[test]
    fn status_kind_priorities() {
        let kind = |s: &BatterySnapshot| status_kind(s, WarnLevel::None, false);
        assert_eq!(kind(&plugged(50.0, true)), StatusKind::Limited);
        assert_eq!(kind(&plugged(50.0, false)), StatusKind::Uncapped);
        let mut at_limit = plugged(80.0, true);
        at_limit.state = ChargeState::PendingCharge;
        assert_eq!(kind(&at_limit), StatusKind::Limited);
        assert_eq!(
            status_kind(&plugged(90.0, false), WarnLevel::None, true),
            StatusKind::FullOnce
        );
        assert_eq!(kind(&BatterySnapshot::unavailable()), StatusKind::NoBattery);
    }

    #[test]
    fn missing_reading_never_warns() {
        let mut w = Warner::default();
        assert_eq!(warn(&mut w, None, &BatterySnapshot::unavailable()), None);
        assert_eq!(w.level, WarnLevel::None);
    }

    #[test]
    fn no_charge_warning_while_plugged_in() {
        let mut w = Warner::default();
        assert_eq!(warn(&mut w, None, &plugged(5.0, true)), None);
    }

    #[test]
    fn critical_is_not_swallowed_by_cooldown() {
        let mut w = Warner::default();
        let low = snap(19.0, ChargeState::Discharging);
        let critical = snap(9.0, ChargeState::Discharging);
        let recovering = snap(13.0, ChargeState::Discharging);
        assert_eq!(warn(&mut w, None, &low), Some(Alert::Low));
        assert_eq!(warn(&mut w, Some(&low), &critical), Some(Alert::Critical));
        assert_eq!(warn(&mut w, Some(&critical), &recovering), None);
    }

    #[test]
    fn limit_reached_only_when_crossed_with_active_limit() {
        let mut w = Warner::default();
        let below = plugged(79.0, true);
        let at = plugged(80.0, true);
        assert_eq!(warn(&mut w, Some(&below), &at), Some(Alert::LimitReached));
        // Nicht beim ersten Messwert und nicht ohne Begrenzung.
        assert_eq!(warn(&mut w, None, &at), None);
        assert_eq!(
            warn(&mut w, Some(&plugged(79.0, false)), &plugged(80.0, false)),
            None
        );
    }

    #[test]
    fn full_once_disables_then_restores_the_limit() {
        let mut c = ChargeControl::default();
        let before = plugged(80.0, true);
        let write = c.start_full_once(&before).unwrap();
        assert!(!write.limit_enabled());
        // Kein zweiter Schreibvorgang, solange einer läuft.
        assert_eq!(c.cancel_full_once(), None);
        assert_eq!(c.set_limit(true), None);
        assert!(!c.finished(true));
        // Veralteter Messwert direkt danach.
        assert_eq!(c.observe(Some(&before), &before), None);
        assert!(c.full_once);

        let charging = plugged(90.0, false);
        assert_eq!(c.observe(Some(&before), &charging), None);
        let done = c.observe(Some(&charging), &plugged(100.0, false)).unwrap();
        assert!(done.limit_enabled());
        assert!(c.finished(true));
        assert!(!c.full_once);
    }

    #[test]
    fn full_once_ends_on_unplug_without_success_message() {
        let mut c = ChargeControl {
            full_once: true,
            ..Default::default()
        };
        let before = plugged(90.0, false);
        let mut after = snap(90.0, ChargeState::Discharging);
        after.limit = limit(false);
        assert_eq!(
            c.observe(Some(&before), &after),
            Some(Write::EndFullOnce { reached: false })
        );
        assert!(!c.finished(true));
    }

    #[test]
    fn full_once_failures_do_not_loop() {
        let mut c = ChargeControl::default();
        c.start_full_once(&plugged(80.0, true));
        c.finished(false);
        assert!(!c.full_once);

        c.full_once = true;
        let full = plugged(100.0, false);
        assert!(c.observe(Some(&full), &full).is_some());
        c.finished(false);
        assert_eq!(c.observe(Some(&full), &full), None);
        // Abbrechen versucht es erneut.
        assert!(c.cancel_full_once().is_some());
    }

    #[test]
    fn full_once_is_dropped_when_limit_is_already_on() {
        // Nach Neustart ...
        let mut c = ChargeControl {
            full_once: true,
            ..Default::default()
        };
        assert_eq!(c.observe(None, &plugged(70.0, true)), None);
        assert!(!c.full_once);
        // ... und wenn jemand sie in den Einstellungen wieder einschaltet.
        c.full_once = true;
        c.observe(Some(&plugged(70.0, false)), &plugged(70.0, true));
        assert!(!c.full_once);
    }

    #[test]
    fn a11y_badge_uses_configured_limit() {
        assert!(!status_badge(StatusKind::Critical, 80).is_empty());
        assert!(!status_badge(StatusKind::Low, 80).is_empty());
        assert_eq!(status_badge(StatusKind::Limited, 60), "60");
        assert_eq!(status_badge(StatusKind::Limited, 85), "85");
        assert_eq!(status_badge(StatusKind::FullOnce, 80), "100");
        assert!(!status_badge(StatusKind::NoBattery, 80).is_empty());
    }

    #[test]
    fn mono_mode_never_encodes_state_only_in_colour() {
        assert_eq!(
            display_color(StatusKind::Charging, 80.0, ColorMode::Mono, false, 20, 10),
            display_color(StatusKind::Normal, 20.0, ColorMode::Mono, false, 20, 10)
        );
    }

    #[test]
    fn gradient_follows_configured_warning_thresholds() {
        assert_eq!(
            display_color(StatusKind::Normal, 15.0, ColorMode::Gradient, false, 20, 10),
            DisplayColor::Warning
        );
        assert_eq!(
            display_color(StatusKind::Normal, 8.0, ColorMode::Gradient, false, 20, 10),
            DisplayColor::Danger
        );
        assert_eq!(
            display_color(StatusKind::Normal, 30.0, ColorMode::Gradient, false, 20, 10),
            DisplayColor::Success
        );
    }

    #[test]
    fn health_is_derived_from_upower_values() {
        let h = snap(80.0, ChargeState::Full).health().unwrap();
        assert_eq!(h.cycle_count, 312);
        assert!((h.capacity_percent - 91.666).abs() < 0.01);
        assert_eq!(h.grade(), HealthGrade::Good);
    }

    #[test]
    fn health_is_none_without_design_capacity() {
        let mut s = snap(80.0, ChargeState::Full);
        s.energy_full_design = 0.0;
        assert!(s.health().is_none());
    }
}
