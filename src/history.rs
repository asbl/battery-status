//! Verlauf: jede Minute ein Messwert (30 Tage), dazu einmal täglich die
//! Kapazität (dauerhaft). Aufgezeichnet wird, solange das Applet läuft.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const KEEP_SECS: u64 = 30 * 24 * 3600;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    pub time: u64,
    pub percent: f64,
    pub watts: Option<f64>,
    pub plugged_in: bool,
    pub cpu: Option<f64>,
    pub brightness: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capacity {
    pub time: u64,
    pub full_wh: f64,
    pub cycles: u32,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn file(name: &str) -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("battery-status").join(name))
}

fn field(value: Option<f64>) -> String {
    value.map_or(String::new(), |v| format!("{v:.2}"))
}

impl Sample {
    fn line(&self) -> String {
        format!(
            "{},{:.1},{},{},{},{}",
            self.time,
            self.percent,
            field(self.watts),
            u8::from(self.plugged_in),
            field(self.cpu),
            field(self.brightness),
        )
    }

    fn parse(line: &str) -> Option<Self> {
        let mut f = line.split(',');
        Some(Self {
            time: f.next()?.parse().ok()?,
            percent: f.next()?.parse().ok()?,
            watts: f.next()?.parse().ok(),
            plugged_in: f.next()? == "1",
            cpu: f.next()?.parse().ok(),
            brightness: f.next()?.parse().ok(),
        })
    }
}

fn read(name: &str) -> String {
    file(name)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default()
}

pub fn load_samples() -> Vec<Sample> {
    let mut samples: Vec<_> = read("history.csv")
        .lines()
        .filter_map(Sample::parse)
        .collect();
    samples.sort_by_key(|s| s.time);
    samples
}

pub fn load_capacity() -> Vec<Capacity> {
    read("capacity.csv")
        .lines()
        .filter_map(|line| {
            let mut f = line.split(',');
            Some(Capacity {
                time: f.next()?.parse().ok()?,
                full_wh: f.next()?.parse().ok()?,
                cycles: f.next()?.parse().ok()?,
            })
        })
        .collect()
}

fn append(name: &str, line: &str) -> std::io::Result<()> {
    let path = file(name).ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")
}

/// Läuft das Applet auf mehreren Bildschirmen, schreibt nur eine Instanz.
fn recently_written(name: &str, secs: u64) -> bool {
    file(name)
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < secs)
}

pub fn record(sample: &Sample) {
    if !recently_written("history.csv", 50)
        && let Err(e) = append("history.csv", &sample.line())
    {
        tracing::warn!("Verlauf konnte nicht gespeichert werden: {e}");
    }
}

pub fn record_capacity(capacity: Capacity) {
    let last = load_capacity().last().map_or(0, |c| c.time);
    if capacity.time.saturating_sub(last) >= 20 * 3600 {
        let line = format!(
            "{},{:.2},{}",
            capacity.time, capacity.full_wh, capacity.cycles
        );
        if let Err(e) = append("capacity.csv", &line) {
            tracing::warn!("Kapazität konnte nicht gespeichert werden: {e}");
        }
    }
}

fn replace(samples: &[Sample]) {
    let Some(path) = file("history.csv") else {
        return;
    };
    let text: String = samples.iter().map(|s| s.line() + "\n").collect();
    if text.is_empty() {
        return;
    }
    let tmp = path.with_extension("csv.tmp");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

/// Beim Start: Altes entfernen. Ein leerer Verlauf wird aus der UPower-Historie
/// vorbefüllt (nur Ladestand und Leistung).
pub async fn prepare() {
    let samples = load_samples();
    if samples.is_empty() {
        replace(&crate::upower::read_history(KEEP_SECS as u32).await);
        return;
    }
    let cutoff = now().saturating_sub(KEEP_SECS);
    let kept: Vec<_> = samples
        .iter()
        .copied()
        .filter(|s| s.time >= cutoff)
        .collect();
    if kept.len() < samples.len() {
        replace(&kept);
    }
}

/// CPU-Auslastung aus zwei Ständen von `/proc/stat`.
#[derive(Debug, Default)]
pub struct CpuLoad {
    previous: Option<(u64, u64)>,
}

fn parse_stat(stat: &str) -> Option<(u64, u64)> {
    let values: Vec<u64> = stat
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|v| v.parse().ok())
        .collect();
    let total = values.iter().sum();
    // idle + iowait
    Some((total, values.get(3)? + values.get(4)?))
}

impl CpuLoad {
    fn update(&mut self, stat: &str) -> Option<f64> {
        let current = parse_stat(stat)?;
        let (total, idle) = self.previous.replace(current)?;
        let total = current.0.checked_sub(total).filter(|&d| d > 0)?;
        let idle = current.1.saturating_sub(idle);
        Some((total.saturating_sub(idle)) as f64 / total as f64 * 100.0)
    }

    pub fn sample(&mut self) -> Option<f64> {
        self.update(&std::fs::read_to_string("/proc/stat").ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_roundtrip_keeps_missing_values() {
        let s = Sample {
            time: 100,
            percent: 58.0,
            watts: Some(9.38),
            plugged_in: true,
            cpu: None,
            brightness: Some(39.0),
        };
        assert_eq!(Sample::parse(&s.line()), Some(s));
        assert_eq!(Sample::parse("kaputt"), None);
    }

    #[test]
    fn cpu_load_from_stat_difference() {
        let mut cpu = CpuLoad::default();
        assert_eq!(cpu.update("cpu 100 0 100 800 0 0 0 0 0 0\n"), None);
        assert_eq!(cpu.update("cpu 150 0 150 900 0 0 0 0 0 0\n"), Some(50.0));
    }
}
