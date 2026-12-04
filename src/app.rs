use cosmic::applet::{menu_button, padded_control};
use cosmic::iced::futures::stream as futures_stream;
use cosmic::iced::{Color, Length, Rectangle, Subscription, window::Id};
use cosmic::prelude::*;
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::theme;
use cosmic::widget;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

use crate::config::Config;
use crate::estimate::{self, PowerAverage};
use crate::fl;
use crate::history::{self, CpuLoad};
use crate::state::{
    Alert, BatterySnapshot, ChargeControl, ChargeState, DisplayColor, HealthGrade, StatusKind,
    Warner, Write, display_color, format_duration, status_badge, status_kind,
};
use crate::system::{self, SystemState};
use crate::{notify, upower};

/// Eingebettetes Icon – funktioniert unabhängig vom Installationspfad.
static ICON_HANDLE: LazyLock<widget::icon::Handle> = LazyLock::new(|| {
    widget::icon::from_svg_bytes(include_bytes!("../assets/battery-status.svg").as_slice())
        .symbolic(true)
});

pub struct AppModel {
    core: cosmic::Core,
    config: Config,
    snapshot: BatterySnapshot,
    /// Letzter gültiger Messwert, für Übergänge (Abstecken, Grenze erreicht).
    last_valid: Option<BatterySnapshot>,
    control: ChargeControl,
    warner: Warner,
    health_notified: bool,
    status_message: Option<String>,
    config_mtime: Option<SystemTime>,
    popup: Option<Id>,
    system: SystemState,
    /// Zielwert in Prozent, solange der Regler benutzt wird.
    brightness_target: Option<i32>,
    brightness_writing: bool,
    average: PowerAverage,
    cpu: CpuLoad,
    settings_window: Option<Child>,
    battery_window: Option<Child>,
    setup_window: Option<Child>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Battery(BatterySnapshot),
    LimitWritten(Result<(), String>),
    System(SystemState),
    SetProfile(String),
    ProfileWritten(Result<(), String>),
    SetBrightness(i32),
    ReleaseBrightness,
    BrightnessWritten(i32, Result<(), String>),
    Record,
    TogglePopup(Rectangle),
    PopupClosed(Id),
    Surface(cosmic::surface::Action),
    SetLimit(bool),
    SetFullOnce(bool),
    ConfigChanged,
    OpenSettings,
    OpenBattery,
    OpenBatteryCareSetup,
    Noop,
}

impl cosmic::Application for AppModel {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "com.github.battery-status";

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(
        core: cosmic::Core,
        _flags: Self::Flags,
    ) -> (Self, Task<cosmic::Action<Self::Message>>) {
        let config = Config::load();
        let control = ChargeControl {
            full_once: config.full_once,
            ..Default::default()
        };
        let app = AppModel {
            core,
            config,
            snapshot: BatterySnapshot::unavailable(),
            last_valid: None,
            control,
            warner: Warner::default(),
            health_notified: false,
            status_message: None,
            config_mtime: config_mtime(),
            popup: None,
            system: SystemState::default(),
            brightness_target: None,
            brightness_writing: false,
            average: PowerAverage::default(),
            cpu: CpuLoad::default(),
            settings_window: None,
            battery_window: None,
            setup_window: None,
        };
        let prepare = Task::perform(history::prepare(), |()| cosmic::Action::App(Message::Noop));
        (app, prepare)
    }

    fn on_close_requested(&self, id: Id) -> Option<Self::Message> {
        Some(Message::PopupClosed(id))
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let kind = self.current_kind();
        let color = display_color(
            kind,
            self.snapshot.percent,
            self.config.color_mode,
            self.config.a11y_high_contrast,
            self.config.warn_low,
            self.config.warn_critical,
        );
        let svg_style = cosmic::theme::Svg::Custom(Rc::new(move |theme: &cosmic::Theme| {
            cosmic::iced_widget::svg::Style {
                color: Some(color_value(color, theme)),
            }
        }));

        let suggested_size = self.core.applet.suggested_size(true);
        let (major_padding, minor_padding) = self.core.applet.suggested_padding(true);
        let (horizontal_padding, vertical_padding) = if self.core.applet.is_horizontal() {
            (major_padding, minor_padding)
        } else {
            (minor_padding, major_padding)
        };

        let make_icon = || {
            widget::icon::icon(ICON_HANDLE.clone())
                .width(Length::Fixed(suggested_size.0 as f32))
                .height(Length::Fixed(suggested_size.1 as f32))
                .class(svg_style.clone())
        };

        let mut row_widget = widget::row()
            .spacing(2.0)
            .align_y(cosmic::iced::alignment::Vertical::Center);
        let mut column_widget = widget::column()
            .spacing(2.0)
            .align_x(cosmic::iced::alignment::Horizontal::Center);
        row_widget = row_widget.push(make_icon());
        column_widget = column_widget.push(make_icon());
        if self.config.show_percentage && self.snapshot.available {
            let percent = self.snapshot.percent;
            row_widget = row_widget.push(widget::text::body(format!("{percent:.0}%")).size(12.0));
            column_widget =
                column_widget.push(widget::text::body(format!("{percent:.0}%")).size(12.0));
        }
        // A11y: Farbe nie alleinige Information.
        let badge = if self.config.a11y_badges {
            status_badge(kind, self.snapshot.limit.map_or(100, |l| l.end))
        } else {
            String::new()
        };
        if !badge.is_empty() {
            row_widget = row_widget.push(widget::text::caption(badge.clone()));
            column_widget = column_widget.push(widget::text::caption(badge));
        }
        let inner: Element<'_, Message> = if self.core.applet.is_horizontal() {
            widget::container(row_widget).center_y(Length::Fill).into()
        } else {
            widget::container(column_widget)
                .center_x(Length::Fill)
                .into()
        };

        let have_popup = self.popup;
        // Nur die Querachse ist fest; entlang des Panels wächst der Button mit
        // Prozentzahl und Badge.
        let button = widget::button::custom(inner);
        let button = if self.core.applet.is_horizontal() {
            button
                .padding([0, horizontal_padding])
                .height(Length::Fixed(
                    (suggested_size.1 + 2 * vertical_padding) as f32,
                ))
        } else {
            button.padding([vertical_padding, 0]).width(Length::Fixed(
                (suggested_size.0 + 2 * horizontal_padding) as f32,
            ))
        };
        let button = button
            .class(theme::Button::AppletIcon)
            .on_press_with_rectangle(move |offset, bounds| {
                if let Some(id) = have_popup {
                    Message::Surface(destroy_popup(id))
                } else {
                    Message::TogglePopup(Rectangle {
                        x: bounds.x - offset.x,
                        y: bounds.y - offset.y,
                        width: bounds.width,
                        height: bounds.height,
                    })
                }
            });
        self.core.applet.autosize_window(button).into()
    }

    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            Message::Battery(snapshot) => return self.on_battery(snapshot),

            Message::LimitWritten(result) => {
                match &result {
                    Ok(()) => self.status_message = None,
                    Err(e) => {
                        tracing::warn!("Ladebegrenzung konnte nicht geschaltet werden: {e}");
                        self.status_message = Some(fl!("status-error"));
                        notify::error(e);
                    }
                }
                if self.control.finished(result.is_ok()) {
                    notify::full_reached();
                }
                self.sync_full_once();
                return Task::perform(upower::read_snapshot(), |s| {
                    cosmic::Action::App(Message::Battery(s))
                });
            }

            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
            }

            Message::TogglePopup(anchor_rect) => {
                if let Some(main_id) = self.core.main_window_id() {
                    let action = app_popup(
                        move |state: &mut AppModel| {
                            let new_id = Id::unique();
                            state.popup = Some(new_id);
                            let mut settings = state
                                .core
                                .applet
                                .get_popup_settings(main_id, new_id, None, None, None);
                            settings.positioner.anchor_rect = Rectangle {
                                x: anchor_rect.x as i32,
                                y: anchor_rect.y as i32,
                                width: anchor_rect.width as i32,
                                height: anchor_rect.height as i32,
                            };
                            settings
                        },
                        Some(Box::new(|state: &AppModel| {
                            build_popup_content(state).map(cosmic::Action::App)
                        })),
                    );
                    return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Surface(
                        action,
                    )));
                }
            }

            Message::Surface(action) => {
                return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Surface(action)));
            }

            Message::System(state) => self.system = state,

            Message::SetProfile(profile) => {
                self.system.active_profile = Some(profile.clone());
                return Task::perform(system::set_profile(profile), |r| {
                    cosmic::Action::App(Message::ProfileWritten(r))
                });
            }

            Message::ProfileWritten(result) => {
                self.report(result);
                return Task::perform(system::read_state(), |s| {
                    cosmic::Action::App(Message::System(s))
                });
            }

            Message::SetBrightness(percent) => {
                self.brightness_target = Some(percent);
                return self.write_brightness(percent);
            }

            Message::ReleaseBrightness => {
                if !self.brightness_writing {
                    self.brightness_target = None;
                }
            }

            // Nie zwei Schreibvorgänge gleichzeitig; der neueste Wert folgt.
            Message::BrightnessWritten(percent, result) => {
                self.brightness_writing = false;
                if let (Some((_, max)), true) = (self.system.brightness, result.is_ok()) {
                    self.system.brightness = Some((raw_brightness(percent, max), max));
                }
                let ok = result.is_ok();
                self.report(result);
                match self.brightness_target {
                    Some(target) if ok && target != percent => {
                        return self.write_brightness(target);
                    }
                    _ => self.brightness_target = None,
                }
            }

            Message::Record => self.record(),

            Message::SetLimit(enabled) => {
                let write = self.control.set_limit(enabled);
                return self.run_write(write);
            }

            Message::SetFullOnce(on) => {
                let write = if on {
                    self.control.start_full_once(&self.snapshot)
                } else {
                    self.control.cancel_full_once()
                };
                return self.run_write(write);
            }

            Message::ConfigChanged => {
                // Eine unlesbare Datei lässt die aktuellen Werte stehen.
                if let Some(config) = Config::try_load() {
                    self.config = config;
                    self.config.full_once = self.control.full_once;
                }
                self.config_mtime = config_mtime();
            }

            Message::OpenSettings => {
                open_window(&mut self.settings_window, "--settings");
                return self.close_popup();
            }

            Message::OpenBattery => {
                open_window(&mut self.battery_window, "--battery");
                return self.close_popup();
            }

            Message::OpenBatteryCareSetup => {
                let Some(installer) = battery_care_installer() else {
                    return Task::none();
                };
                let result = launch_window(
                    &mut self.setup_window,
                    Command::new("/usr/bin/cosmic-term")
                        .args(["--no-daemon", "-e", "/usr/bin/bash", "-c"])
                        .arg(
                            r#"/usr/bin/sudo -- "$1" && exit 0
printf '\n%s\n' "$2"
read -r _"#,
                        )
                        .arg("battery-care-setup")
                        .arg(installer)
                        .arg(fl!("battery-care-setup-failed")),
                );
                if let Err(error) = result {
                    tracing::warn!("Akku-Einrichtung konnte nicht geöffnet werden: {error}");
                    self.status_message = Some(fl!("status-error"));
                    return Task::none();
                }
                return self.close_popup();
            }

            Message::Noop => {}
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let battery = upower::battery_subscription().map(Message::Battery);
        let last = self.config_mtime;
        let config = Subscription::run_with_id(
            "battery-status-config-watch",
            futures_stream::unfold(last, |last| async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let now = config_mtime();
                    if now != last {
                        return Some((Message::ConfigChanged, now));
                    }
                }
            }),
        );
        let system = system::system_subscription().map(Message::System);
        let record = cosmic::iced::time::every(Duration::from_secs(60)).map(|_| Message::Record);
        Subscription::batch([battery, config, system, record])
    }

    fn style(&self) -> Option<cosmic::iced_runtime::Appearance> {
        Some(cosmic::applet::style())
    }
}

impl AppModel {
    fn current_kind(&self) -> StatusKind {
        status_kind(&self.snapshot, self.warner.level, self.control.full_once)
    }

    fn on_battery(&mut self, snapshot: BatterySnapshot) -> Task<cosmic::Action<Message>> {
        self.snapshot = snapshot;
        if !self.snapshot.available {
            return Task::none();
        }
        let previous = self.last_valid.replace(self.snapshot.clone());
        self.average.push(
            history::now(),
            self.snapshot.energy_rate,
            self.snapshot.plugged_in,
        );
        let alert = self.warner.observe(
            previous.as_ref(),
            &self.snapshot,
            self.control.full_once,
            (self.config.warn_low, self.config.warn_critical),
            Duration::from_secs(self.config.warning_cooldown_min.saturating_mul(60)),
            self.config.warnings_enabled,
            Instant::now(),
        );
        match alert {
            // COSMIC warnt selbst bei leerem Akku; sonst käme alles doppelt.
            Some(Alert::Low) if self.config.charge_warnings => notify::low(self.snapshot.percent),
            Some(Alert::Critical) if self.config.charge_warnings => {
                notify::critical(self.snapshot.percent)
            }
            Some(Alert::LimitReached) => notify::cap_reached(self.snapshot.percent),
            Some(Alert::Low | Alert::Critical) | None => {}
        }

        if self.config.warnings_enabled
            && let Some(health) = self.snapshot.health()
        {
            let poor = health.grade() == HealthGrade::Poor;
            if poor && !self.health_notified {
                notify::health_degraded(health.capacity_percent, health.cycle_count);
            }
            self.health_notified = poor;
        }

        let write = self.control.observe(previous.as_ref(), &self.snapshot);
        self.run_write(write)
    }

    fn sync_full_once(&mut self) {
        let full_once = self.control.full_once;
        if self.config.full_once != full_once {
            self.config = Config::update(|c| c.full_once = full_once);
        }
    }

    fn report(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            tracing::warn!("Änderung fehlgeschlagen: {e}");
            self.status_message = Some(fl!("status-error"));
        }
    }

    fn write_brightness(&mut self, percent: i32) -> Task<cosmic::Action<Message>> {
        let Some((_, max)) = self.system.brightness else {
            return Task::none();
        };
        if self.brightness_writing {
            return Task::none();
        }
        self.brightness_writing = true;
        Task::perform(
            system::set_brightness(raw_brightness(percent, max)),
            move |r| cosmic::Action::App(Message::BrightnessWritten(percent, r)),
        )
    }

    fn close_popup(&mut self) -> Task<cosmic::Action<Message>> {
        match self.popup.take() {
            Some(id) => Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Surface(
                destroy_popup(id),
            ))),
            None => Task::none(),
        }
    }

    fn record(&mut self) {
        let cpu = self.cpu.sample();
        let s = &self.snapshot;
        if !s.available {
            return;
        }
        let time = history::now();
        history::record(&history::Sample {
            time,
            percent: s.percent,
            watts: Some(s.energy_rate),
            plugged_in: s.plugged_in,
            cpu,
            brightness: self
                .system
                .brightness
                .map(|(v, max)| f64::from(v) / f64::from(max) * 100.0),
        });
        if s.energy_full > 0.0 {
            history::record_capacity(history::Capacity {
                time,
                full_wh: s.energy_full,
                cycles: s.cycle_count,
            });
        }
    }

    /// "ca. 3:30 h bis leer" bzw. "ca. 40 min bis 80 %".
    fn remaining(&self) -> Option<String> {
        let s = &self.snapshot;
        if !s.available {
            return None;
        }
        let watts = self.average.watts()?;
        if !s.plugged_in {
            let time = format_duration(estimate::time_to_empty(s.energy, watts)?);
            return Some(fl!("time-remaining", time = time));
        }
        if s.state != ChargeState::Charging {
            return None;
        }
        let target = match s.limit {
            Some(l) if l.enabled => l.end,
            _ => 100,
        };
        let secs = estimate::time_to_charge(s.percent, f64::from(target), s.energy_full, watts)?;
        Some(fl!(
            "time-to-target",
            time = format_duration(secs),
            target = (i64::from(target))
        ))
    }

    fn run_write(&mut self, write: Option<Write>) -> Task<cosmic::Action<Message>> {
        // Vor dem Schreiben speichern, damit ein Absturz die Grenze nicht vergisst.
        self.sync_full_once();
        match write {
            Some(write) => {
                Task::perform(upower::set_charge_limit(write.limit_enabled()), |result| {
                    cosmic::Action::App(Message::LimitWritten(result))
                })
            }
            None => Task::none(),
        }
    }
}

fn config_mtime() -> Option<SystemTime> {
    Config::config_path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
}

/// Lokalisierte Statusbeschreibung (A11y) – die reine Logik bleibt sprachneutral.
fn status_text(kind: StatusKind) -> String {
    match kind {
        StatusKind::NoBattery => fl!("status-no-battery"),
        StatusKind::Critical => fl!("status-critical"),
        StatusKind::Low => fl!("status-low"),
        StatusKind::Charging => fl!("status-charging"),
        StatusKind::Limited => fl!("status-limited"),
        StatusKind::FullOnce => fl!("status-full-once"),
        StatusKind::Uncapped => fl!("status-uncapped"),
        StatusKind::Normal => fl!("status-normal"),
    }
}

pub fn health_grade_text(grade: HealthGrade) -> String {
    match grade {
        HealthGrade::Good => fl!("health-good"),
        HealthGrade::Fair => fl!("health-fair"),
        HealthGrade::Poor => fl!("health-poor"),
    }
}

/// Farben aus dem aktiven Theme, damit Hell/Dunkel/Kontrast passen.
fn color_value(color: DisplayColor, theme: &cosmic::Theme) -> Color {
    let cosmic = theme.cosmic();
    match color {
        DisplayColor::Danger => cosmic.destructive_color().into(),
        DisplayColor::Warning => cosmic.warning_color().into(),
        DisplayColor::Success => cosmic.success_color().into(),
        DisplayColor::Accent => cosmic.accent_color().into(),
        DisplayColor::Purple => cosmic.palette.accent_purple.into(),
        DisplayColor::Muted => cosmic.palette.neutral_6.into(),
    }
}

fn raw_brightness(percent: i32, max: i32) -> i32 {
    (i64::from(max) * i64::from(percent.clamp(1, 100)) / 100).max(1) as i32
}

/// Startet das eigene Programm als Fenster, höchstens einmal je Art.
fn open_window(child: &mut Option<Child>, argument: &str) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Err(error) = launch_window(child, Command::new(exe).arg(argument)) {
        tracing::warn!("Fenster konnte nicht geöffnet werden: {error}");
    }
}

fn launch_window(child: &mut Option<Child>, command: &mut Command) -> std::io::Result<()> {
    if child
        .as_mut()
        .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    {
        return Ok(());
    }
    // Die Panel-Sockets gehören nur dem Applet.
    *child = Some(
        command
            .env_remove("WAYLAND_SOCKET")
            .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
            .spawn()?,
    );
    Ok(())
}

fn battery_care_installer() -> Option<PathBuf> {
    let behaviour =
        std::fs::read_to_string("/sys/class/power_supply/BAT0/charge_behaviour").ok()?;
    if !behaviour.contains("force-discharge") || !behaviour.contains("inhibit-charge") {
        return None;
    }
    let path = dirs::data_dir()?.join("battery-status/thinkpad/install.sh");
    path.is_file().then_some(path)
}

fn divider<'a>() -> Element<'a, Message> {
    let spacing = theme::active().cosmic().spacing;
    padded_control(widget::divider::horizontal::default())
        .padding([spacing.space_xxs, spacing.space_s])
        .into()
}

fn header_section(state: &AppModel) -> Element<'_, Message> {
    let snapshot = &state.snapshot;
    let mut details = status_text(state.current_kind());
    if snapshot.available {
        details = format!("{:.0} % · {details}", snapshot.percent);
    }
    let mut column = widget::column()
        .push(widget::text::heading(fl!("header-battery")))
        .push(widget::text::body(details));
    if let Some(remaining) = state.remaining() {
        column = column.push(widget::text::caption(remaining));
    }
    if let Some(message) = &state.status_message {
        column = column.push(
            widget::text::caption(message.clone()).class(theme::Text::Color(color_value(
                DisplayColor::Danger,
                &theme::active(),
            ))),
        );
    }
    padded_control(column).into()
}

fn profile_text(profile: &str) -> String {
    match profile {
        "power-saver" => fl!("profile-power-saver"),
        "balanced" => fl!("profile-balanced"),
        "performance" => fl!("profile-performance"),
        other => other.to_string(),
    }
}

fn profile_section<'a>(
    mut content: widget::Column<'a, Message>,
    state: &'a AppModel,
) -> widget::Column<'a, Message> {
    content = content.push(padded_control(widget::text::heading(fl!(
        "header-profiles"
    ))));
    let active = state.system.active_profile.as_deref();
    for name in &state.system.profiles {
        let selected = active == Some(name.as_str());
        let mut row = widget::row()
            .push(widget::text::body(profile_text(name)).width(Length::Fill))
            .align_y(cosmic::iced::alignment::Vertical::Center);
        if selected {
            row = row.push(widget::icon::from_name("object-select-symbolic").size(16));
        }
        content = content.push(menu_button(row).on_press(Message::SetProfile(name.clone())));
    }
    content
}

fn brightness_section<'a>(
    content: widget::Column<'a, Message>,
    state: &'a AppModel,
) -> widget::Column<'a, Message> {
    let Some((value, max)) = state.system.brightness else {
        return content;
    };
    let percent = state
        .brightness_target
        .unwrap_or_else(|| ((i64::from(value) * 100 + i64::from(max) / 2) / i64::from(max)) as i32);
    content
        .push(padded_control(widget::text::heading(fl!(
            "header-brightness"
        ))))
        .push(padded_control(
            widget::row()
                .spacing(8.0)
                .align_y(cosmic::iced::alignment::Vertical::Center)
                .push(widget::icon::from_name("display-brightness-symbolic").size(16))
                .push(
                    widget::slider(1..=100, percent.clamp(1, 100), Message::SetBrightness)
                        .on_release(Message::ReleaseBrightness),
                )
                .push(widget::text::body(format!("{percent} %")).width(Length::Fixed(48.0))),
        ))
        .push(divider())
}

/// Zeile mit Beschriftung (und optionaler Erläuterung) links, Schalter rechts.
fn toggle_row<'a>(
    label: String,
    note: Option<String>,
    on: bool,
    message: Option<fn(bool) -> Message>,
) -> Element<'a, Message> {
    let mut text = widget::column()
        .push(widget::text::body(label))
        .width(Length::Fill);
    if let Some(note) = note {
        text = text.push(widget::text::caption(note));
    }
    padded_control(
        widget::row()
            .push(text)
            .push(widget::toggler(on).on_toggle_maybe(message))
            .align_y(cosmic::iced::alignment::Vertical::Center)
            .spacing(8.0),
    )
    .into()
}

fn charge_limit_section<'a>(
    content: widget::Column<'a, Message>,
    state: &'a AppModel,
) -> widget::Column<'a, Message> {
    let Some(limit) = state.snapshot.limit else {
        return content.push(padded_control(widget::text::caption(fl!(
            "limit-unsupported"
        ))));
    };
    let control = &state.control;
    let idle = control.pending.is_none();
    let limit_on = control.pending.map_or(limit.enabled, Write::limit_enabled);
    let full_once = match control.pending {
        Some(Write::StartFullOnce) => true,
        Some(Write::EndFullOnce { .. }) => false,
        _ => control.full_once,
    };
    let status = if limit.enabled {
        fl!(
            "status-active",
            start = (i64::from(limit.start)),
            end = (i64::from(limit.end))
        )
    } else {
        fl!("status-limit-off")
    };
    let note = if control.restore_failed {
        Some(fl!("restore-failed"))
    } else if full_once {
        Some(fl!("full-once-active"))
    } else {
        None
    };
    let can_toggle_full = idle && (control.full_once || limit.enabled);
    let care_active = Path::new("/run/thinkpad-battery-care/active").is_file();
    content
        .push(toggle_row(
            fl!("label-cap"),
            Some(status),
            limit_on,
            idle.then_some(Message::SetLimit as fn(bool) -> Message),
        ))
        .push_maybe(
            (limit_on && care_active)
                .then(|| padded_control(widget::text::caption(fl!("status-thinkpad-care")))),
        )
        .push(toggle_row(
            fl!("label-full-once"),
            note,
            full_once,
            can_toggle_full.then_some(Message::SetFullOnce as fn(bool) -> Message),
        ))
        .push_maybe(
            (!care_active && battery_care_installer().is_some()).then(|| {
                menu_button(widget::text::body(fl!("battery-care-setup")))
                    .on_press(Message::OpenBatteryCareSetup)
            }),
        )
}

fn build_popup_content(state: &AppModel) -> Element<'_, Message> {
    let spacing = theme::active().cosmic().spacing;
    let mut content = widget::column()
        .padding([spacing.space_xxs, 0])
        .push(header_section(state))
        .push(divider());

    if !state.system.profiles.is_empty() {
        content = profile_section(content, state).push(divider());
    }
    content = brightness_section(content, state);
    content = charge_limit_section(content, state).push(divider());
    content = content
        .push(menu_button(widget::text::body(fl!("menu-battery"))).on_press(Message::OpenBattery))
        .push(
            menu_button(widget::text::body(fl!("menu-settings"))).on_press(Message::OpenSettings),
        );

    // Scrollbar nur, falls der Bildschirm zu niedrig ist.
    state
        .core
        .applet
        .popup_container(widget::scrollable(content))
        .into()
}
