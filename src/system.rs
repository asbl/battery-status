//! Leistungsmodi (power-profiles-daemon) und Display-Helligkeit
//! (cosmic-settings-daemon), wie im COSMIC-Akku-Applet.

use cosmic::iced::Subscription;
use cosmic::iced::futures::SinkExt;
use cosmic::iced::stream;
use std::collections::HashMap;
use std::time::Duration;
use zbus::proxy;
use zbus::zvariant::OwnedValue;

#[proxy(
    interface = "org.freedesktop.UPower.PowerProfiles",
    default_service = "org.freedesktop.UPower.PowerProfiles",
    default_path = "/org/freedesktop/UPower/PowerProfiles"
)]
trait PowerProfiles {
    #[zbus(property)]
    fn active_profile(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_active_profile(&self, profile: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn profiles(&self) -> zbus::Result<Vec<HashMap<String, OwnedValue>>>;
}

#[proxy(
    interface = "com.system76.CosmicSettingsDaemon",
    default_service = "com.system76.CosmicSettingsDaemon",
    default_path = "/com/system76/CosmicSettingsDaemon"
)]
trait SettingsDaemon {
    #[zbus(property)]
    fn display_brightness(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn set_display_brightness(&self, value: i32) -> zbus::Result<()>;
    #[zbus(property)]
    fn max_display_brightness(&self) -> zbus::Result<i32>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemState {
    pub profiles: Vec<String>,
    pub active_profile: Option<String>,
    /// (aktuell, maximal) in Rohwerten.
    pub brightness: Option<(i32, i32)>,
}

async fn read_profiles() -> zbus::Result<(Vec<String>, String)> {
    let conn = zbus::Connection::system().await?;
    let proxy = PowerProfilesProxy::new(&conn).await?;
    let names = proxy
        .profiles()
        .await?
        .into_iter()
        .filter_map(|mut p| p.remove("Profile"))
        .filter_map(|v| String::try_from(v).ok())
        .collect();
    Ok((names, proxy.active_profile().await?))
}

async fn read_brightness() -> zbus::Result<(i32, i32)> {
    let conn = zbus::Connection::session().await?;
    let proxy = SettingsDaemonProxy::new(&conn).await?;
    Ok((
        proxy.display_brightness().await?,
        proxy.max_display_brightness().await?,
    ))
}

pub async fn read_state() -> SystemState {
    let (profiles, active_profile) = match read_profiles().await {
        Ok((profiles, active)) => (profiles, Some(active)),
        Err(_) => (Vec::new(), None),
    };
    SystemState {
        profiles,
        active_profile,
        brightness: read_brightness()
            .await
            .ok()
            .filter(|&(value, max)| value >= 0 && max > 0),
    }
}

pub async fn set_profile(profile: String) -> Result<(), String> {
    let write = async {
        let conn = zbus::Connection::system().await?;
        PowerProfilesProxy::new(&conn)
            .await?
            .set_active_profile(&profile)
            .await
    };
    write.await.map_err(|e| e.to_string())
}

pub async fn set_brightness(value: i32) -> Result<(), String> {
    let write = async {
        let conn = zbus::Connection::session().await?;
        SettingsDaemonProxy::new(&conn)
            .await?
            .set_display_brightness(value)
            .await
    };
    write.await.map_err(|e| e.to_string())
}

pub fn system_subscription() -> Subscription<SystemState> {
    Subscription::run_with_id(
        "battery-status-system",
        stream::channel(4, |mut output| async move {
            loop {
                let _ = output.send(read_state().await).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    /// Nur lesend: `cargo test -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "braucht eine COSMIC-Sitzung"]
    async fn reads_real_system_state() {
        let state = super::read_state().await;
        println!("{state:?}");
        assert!(state.active_profile.is_some());
        assert!(state.brightness.is_some());
    }
}
