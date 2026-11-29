//! UPower über den System-Bus: Akkuzustand lesen und Ladebegrenzung schalten.
//!
//! UPower kann die Begrenzung nur ein- und ausschalten; die Werte (z. B. 75/80)
//! legt das System fest. Erlaubt ist das in der aktiven Sitzung ohne Passwort.
//! Gepollt wird alle 2 Sekunden, damit auch Änderungen aus den
//! COSMIC-Einstellungen ankommen.

use cosmic::iced::Subscription;
use cosmic::iced::futures::SinkExt;
use cosmic::iced::stream;
use std::collections::HashMap;
use std::time::Duration;
use zbus::fdo::PropertiesProxy;
use zbus::proxy;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::history::Sample;
use crate::state::{BatterySnapshot, ChargeLimit, ChargeState};

const SERVICE: &str = "org.freedesktop.UPower";
const DEVICE_IFACE: &str = "org.freedesktop.UPower.Device";

#[proxy(
    interface = "org.freedesktop.UPower",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower"
)]
trait Upower {
    fn enumerate_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;

    #[zbus(property)]
    fn on_battery(&self) -> zbus::Result<bool>;
}

#[proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower"
)]
trait Device {
    fn enable_charge_threshold(&self, enabled: bool) -> zbus::Result<()>;

    fn get_history(
        &self,
        kind: &str,
        timespan: u32,
        resolution: u32,
    ) -> zbus::Result<Vec<(u32, f64, u32)>>;
}

type Props = HashMap<String, OwnedValue>;

fn get<T: TryFrom<OwnedValue>>(props: &Props, name: &str) -> Option<T> {
    props
        .get(name)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| T::try_from(v).ok())
}

/// Erster System-Akku (`Type == 2`, `PowerSupply`) samt Eigenschaften.
async fn find_battery(
    conn: &zbus::Connection,
    upower: &UpowerProxy<'_>,
) -> zbus::Result<Option<(OwnedObjectPath, Props)>> {
    for path in upower.enumerate_devices().await? {
        let props = PropertiesProxy::builder(conn)
            .destination(SERVICE)?
            .path(path.as_str())?
            .build()
            .await?
            .get_all(zbus::names::InterfaceName::try_from(DEVICE_IFACE)?)
            .await?;
        if get::<u32>(&props, "Type") == Some(2) && get::<bool>(&props, "PowerSupply") == Some(true)
        {
            return Ok(Some((path, props)));
        }
    }
    Ok(None)
}

async fn try_read() -> zbus::Result<Option<BatterySnapshot>> {
    let conn = zbus::Connection::system().await?;
    let upower = UpowerProxy::new(&conn).await?;
    let Some((_, props)) = find_battery(&conn, &upower).await? else {
        return Ok(None);
    };
    // Ohne Prozentwert gibt es keinen gültigen Messwert (nie "0 %" erfinden).
    let Some(percent) = get::<f64>(&props, "Percentage") else {
        return Ok(None);
    };
    let limit =
        (get::<bool>(&props, "ChargeThresholdSupported") == Some(true)).then(|| ChargeLimit {
            enabled: get(&props, "ChargeThresholdEnabled").unwrap_or(false),
            start: get(&props, "ChargeStartThreshold").unwrap_or(0),
            end: get(&props, "ChargeEndThreshold").unwrap_or(100),
        });
    Ok(Some(BatterySnapshot {
        available: true,
        percent: percent.clamp(0.0, 100.0),
        state: ChargeState::from(get::<u32>(&props, "State").unwrap_or(0)),
        plugged_in: !upower.on_battery().await?,
        limit,
        time_to_empty: get(&props, "TimeToEmpty").unwrap_or(0),
        time_to_full: get(&props, "TimeToFull").unwrap_or(0),
        energy: get(&props, "Energy").unwrap_or(0.0),
        energy_rate: get(&props, "EnergyRate").unwrap_or(0.0),
        energy_full: get(&props, "EnergyFull").unwrap_or(0.0),
        energy_full_design: get(&props, "EnergyFullDesign").unwrap_or(0.0),
        cycle_count: get::<i32>(&props, "ChargeCycles")
            .and_then(|c| u32::try_from(c).ok())
            .unwrap_or(0),
    }))
}

/// Liefert bei Fehlern einen "nicht verfügbar"-Snapshot.
pub async fn read_snapshot() -> BatterySnapshot {
    match try_read().await {
        Ok(snapshot) => snapshot.unwrap_or_default(),
        Err(e) => {
            tracing::warn!("UPower nicht lesbar: {e}");
            BatterySnapshot::unavailable()
        }
    }
}

/// Ladebegrenzung ein- oder ausschalten.
pub async fn set_charge_limit(enabled: bool) -> Result<(), String> {
    let write = async {
        let conn = zbus::Connection::system().await?;
        let upower = UpowerProxy::new(&conn).await?;
        let Some((path, _)) = find_battery(&conn, &upower).await? else {
            return Err(zbus::Error::Failure("no battery".into()));
        };
        DeviceProxy::builder(&conn)
            .path(path)?
            .build()
            .await?
            .enable_charge_threshold(enabled)
            .await
    };
    write.await.map_err(|e| e.to_string())
}

/// Ladestand und Leistung aus der UPower-Historie (ohne root lesbar).
pub async fn read_history(timespan: u32) -> Vec<Sample> {
    let read = async {
        let conn = zbus::Connection::system().await?;
        let upower = UpowerProxy::new(&conn).await?;
        let Some((path, _)) = find_battery(&conn, &upower).await? else {
            return Ok(Vec::new());
        };
        let device = DeviceProxy::builder(&conn).path(path)?.build().await?;
        let charge = device.get_history("charge", timespan, 5000).await?;
        let rate = device.get_history("rate", timespan, 5000).await?;
        zbus::Result::Ok(merge_history(charge, rate))
    };
    read.await.unwrap_or_default()
}

/// Zustand 1 = lädt, 4 = voll, 5 = wartet am Netzteil; 0 = unbrauchbar.
fn merge_history(mut charge: Vec<(u32, f64, u32)>, mut rate: Vec<(u32, f64, u32)>) -> Vec<Sample> {
    charge.sort_by_key(|c| c.0);
    rate.sort_by_key(|r| r.0);
    let mut rates = rate.into_iter().peekable();
    let mut watts = None;
    charge
        .into_iter()
        .filter(|&(_, _, state)| state != 0)
        .map(|(time, percent, state)| {
            while let Some(r) = rates.next_if(|r| r.0 <= time) {
                watts = Some((r.0, r.1));
            }
            Sample {
                time: u64::from(time),
                percent,
                watts: watts.filter(|w| time - w.0 <= 300).map(|w| w.1),
                plugged_in: matches!(state, 1 | 4 | 5),
                cpu: None,
                brightness: None,
            }
        })
        .collect()
}

pub fn battery_subscription() -> Subscription<BatterySnapshot> {
    Subscription::run_with_id(
        "battery-status-upower",
        stream::channel(8, |mut output| async move {
            loop {
                let snapshot = read_snapshot().await;
                let _ = output.send(snapshot).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_merged_by_time() {
        let samples = merge_history(
            vec![(200, 51.0, 1), (100, 50.0, 2), (150, 0.0, 0)],
            vec![(90, 9.0, 2), (190, 30.0, 1)],
        );
        assert_eq!(samples.len(), 2);
        assert_eq!(
            (samples[0].watts, samples[0].plugged_in),
            (Some(9.0), false)
        );
        assert_eq!(
            (samples[1].watts, samples[1].plugged_in),
            (Some(30.0), true)
        );
    }

    /// Nur lesend, gegen das echte System: `cargo test -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "braucht UPower und einen Akku"]
    async fn reads_real_battery() {
        let snapshot = read_snapshot().await;
        println!("{snapshot:#?}");
        assert!(snapshot.available);
    }
}
