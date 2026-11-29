//! Eigene Restzeit-Schätzung.
//!
//! UPower teilt die fehlende bzw. verbleibende Energie durch die *momentane*
//! Leistung und rechnet beim Laden immer bis 100 %. Hier wird die Leistung über
//! 10 Minuten gemittelt, bis zur aktiven Ladegrenze gerechnet und das langsame
//! Laden oberhalb von 80 % berücksichtigt.

use std::collections::VecDeque;

const WINDOW_SECS: u64 = 600;
/// Größere Lücke: Rechner hat geschlafen, alte Werte verwerfen.
const MAX_GAP_SECS: u64 = 30;
const TAPER_START: f64 = 80.0;
/// Mittlere Leistung oberhalb von 80 % relativ zur Leistung davor (grob, aus
/// einer gemessenen Ladung dieses Akkus).
const TAPER_FACTOR_AHEAD: f64 = 0.35;
/// Dasselbe, wenn schon in dieser Phase geladen wird (Leistung sinkt weiter).
const TAPER_FACTOR_WITHIN: f64 = 0.6;

#[derive(Debug, Default)]
pub struct PowerAverage {
    samples: VecDeque<(u64, f64)>,
    plugged_in: bool,
}

impl PowerAverage {
    pub fn push(&mut self, now: u64, watts: f64, plugged_in: bool) {
        let gap = self
            .samples
            .back()
            .is_some_and(|&(t, _)| now.saturating_sub(t) > MAX_GAP_SECS);
        if gap || plugged_in != self.plugged_in {
            self.samples.clear();
            self.plugged_in = plugged_in;
        }
        // Unter 0,5 W ist es keine Lade- oder Entladeleistung.
        if watts >= 0.5 {
            self.samples.push_back((now, watts));
        }
        while self
            .samples
            .front()
            .is_some_and(|&(t, _)| now.saturating_sub(t) > WINDOW_SECS)
        {
            self.samples.pop_front();
        }
    }

    pub fn watts(&self) -> Option<f64> {
        let n = self.samples.len();
        (n > 0).then(|| self.samples.iter().map(|&(_, w)| w).sum::<f64>() / n as f64)
    }
}

/// Sekunden bis leer.
pub fn time_to_empty(energy_wh: f64, watts: f64) -> Option<i64> {
    (energy_wh > 0.0 && watts > 0.0).then(|| (energy_wh / watts * 3600.0) as i64)
}

/// Sekunden vom aktuellen Stand bis `target` Prozent.
pub fn time_to_charge(percent: f64, target: f64, full_wh: f64, watts: f64) -> Option<i64> {
    if percent >= target || full_wh <= 0.0 || watts <= 0.0 {
        return None;
    }
    let wh = |from: f64, to: f64| (to - from).max(0.0) / 100.0 * full_wh;
    let hours = if percent >= TAPER_START {
        wh(percent, target) / (watts * TAPER_FACTOR_WITHIN)
    } else {
        wh(percent, target.min(TAPER_START)) / watts
            + wh(TAPER_START, target) / (watts * TAPER_FACTOR_AHEAD)
    };
    Some((hours * 3600.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn average_smooths_and_resets() {
        let mut avg = PowerAverage::default();
        avg.push(0, 10.0, false);
        avg.push(2, 20.0, false);
        assert_eq!(avg.watts(), Some(15.0));
        // Nach dem Schlafen zählt nur der neue Wert.
        avg.push(1000, 8.0, false);
        assert_eq!(avg.watts(), Some(8.0));
        // Anstecken ebenso.
        avg.push(1002, 40.0, true);
        assert_eq!(avg.watts(), Some(40.0));
    }

    #[test]
    fn charging_stops_at_the_limit_and_slows_above_80() {
        assert_eq!(time_to_charge(40.0, 80.0, 50.0, 20.0), Some(3600));
        let full = time_to_charge(40.0, 100.0, 50.0, 20.0).unwrap();
        assert!(full > 3600 + 3600 / 2);
        assert_eq!(time_to_charge(80.0, 80.0, 50.0, 20.0), None);
    }

    #[test]
    fn discharge_time() {
        assert_eq!(time_to_empty(30.0, 10.0), Some(10_800));
        assert_eq!(time_to_empty(30.0, 0.0), None);
    }
}
