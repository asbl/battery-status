//! Benachrichtigungen über `org.freedesktop.Notifications` (notify-rust).
//!Alle Aufrufe sind nicht-blockierend; ein fehlgeschlagener Daemon ist nicht fatal.

use notify_rust::{Notification, Urgency};
use std::thread;

use crate::fl;

const APP_NAME: &str = "Battery Status";

fn send(title: String, body: String, urgency: Urgency, timeout_ms: i32) {
    thread::spawn(move || {
        if let Err(e) = Notification::new()
            .appname(APP_NAME)
            .summary(&title)
            .body(&body)
            .hint(notify_rust::Hint::DesktopEntry(
                "com.github.battery-status".to_string(),
            ))
            .urgency(urgency)
            .timeout(timeout_ms)
            .show()
        {
            tracing::debug!("Benachrichtigung nicht möglich: {e}");
        }
    });
}

pub fn low(percent: f64) {
    send(
        fl!("notification-low-title"),
        fl!("notification-low-body", percent = (percent as i64)),
        Urgency::Normal,
        5000,
    );
}

pub fn critical(percent: f64) {
    send(
        fl!("notification-critical-title"),
        fl!("notification-critical-body", percent = (percent as i64)),
        Urgency::Critical,
        10000,
    );
}

pub fn cap_reached(percent: f64) {
    send(
        fl!("notification-cap-title"),
        fl!("notification-cap-body", percent = (percent as i64)),
        Urgency::Low,
        4000,
    );
}

pub fn full_reached() {
    send(
        fl!("notification-full-title"),
        fl!("notification-full-body"),
        Urgency::Normal,
        5000,
    );
}

pub fn error(details: &str) {
    send(
        fl!("notification-error-title"),
        fl!("notification-error-body", error = details.to_string()),
        Urgency::Normal,
        6000,
    );
}

pub fn health_degraded(capacity_percent: f64, cycles: u32) {
    send(
        fl!("notification-health-title"),
        fl!(
            "notification-health-body",
            capacity = (capacity_percent as i64),
            count = (cycles as i64)
        ),
        Urgency::Low,
        5000,
    );
}
