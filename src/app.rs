use cosmic::applet::{menu_button, padded_control};
use cosmic::iced::futures::stream as futures_stream;
use cosmic::iced::{Color, Length, Rectangle, Subscription, window::Id};
use cosmic::prelude::*;
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::theme;
use cosmic::widget;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

use crate::config::{ColorMode, Config};
use crate::fl;
use crate::state::{
    Alert, BatterySnapshot, ChargeControl, ChargeState, DisplayColor, HealthGrade, StatusKind,
    Warner, Write, display_color, format_duration, status_badge, status_kind,
};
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
}

#[derive(Debug, Clone)]
pub enum Message {
    Battery(BatterySnapshot),
    LimitWritten(Result<(), String>),
    TogglePopup(Rectangle),
    PopupClosed(Id),
    Surface(cosmic::surface::Action),
    SetShowPercentage(bool),
    SetColorMode(ColorMode),
    SetWarnings(bool),
    SetA11yBadges(bool),
    SetHighContrast(bool),
    SetShowHealth(bool),
    SetLimit(bool),
    StartFullOnce,
    CancelFullOnce,
    ConfigChanged,
    OpenSettings,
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
        };
        (app, Task::none())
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

            Message::SetShowPercentage(value) => {
                self.config.show_percentage = value;
                self.config.persist();
            }

            Message::SetColorMode(mode) => {
                self.config.color_mode = mode;
                self.config.persist();
            }

            Message::SetWarnings(value) => {
                self.config.warnings_enabled = value;
                self.config.persist();
            }

            Message::SetA11yBadges(value) => {
                self.config.a11y_badges = value;
                self.config.persist();
            }

            Message::SetHighContrast(value) => {
                self.config.a11y_high_contrast = value;
                self.config.persist();
            }

            Message::SetShowHealth(value) => {
                self.config.show_health = value;
                self.config.persist();
            }

            Message::SetLimit(enabled) => {
                let write = self.control.set_limit(enabled);
                return self.run_write(write);
            }

            Message::StartFullOnce => {
                let write = self.control.start_full_once(&self.snapshot);
                return self.run_write(write);
            }

            Message::CancelFullOnce => {
                let write = self.control.cancel_full_once();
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
                return Task::perform(
                    async {
                        let _ = std::process::Command::new("cosmic-settings")
                            .arg("power")
                            .spawn();
                    },
                    |()| cosmic::Action::App(Message::Noop),
                );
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
        Subscription::batch([battery, config])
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
            Some(Alert::Low) => notify::low(self.snapshot.percent),
            Some(Alert::Critical) => notify::critical(self.snapshot.percent),
            Some(Alert::LimitReached) => notify::cap_reached(self.snapshot.percent),
            None => {}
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
        if self.config.full_once != self.control.full_once {
            self.config.full_once = self.control.full_once;
            self.config.persist();
        }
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

fn health_grade_text(grade: HealthGrade) -> String {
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

/// Zeile mit Beschriftung links und Steuerelement rechts.
fn label_row<'a>(label: String, control: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    padded_control(
        widget::row()
            .push(widget::text::body(label).width(Length::Fill))
            .push(control)
            .align_y(cosmic::iced::alignment::Vertical::Center)
            .spacing(8.0),
    )
    .into()
}

fn divider<'a>() -> Element<'a, Message> {
    let spacing = theme::active().cosmic().spacing;
    padded_control(widget::divider::horizontal::default())
        .padding([spacing.space_xxs, spacing.space_s])
        .into()
}

fn header_section(state: &AppModel) -> Element<'_, Message> {
    let snapshot = &state.snapshot;
    let kind = state.current_kind();
    let headline = if snapshot.available {
        format!("{} · {:.0}%", status_text(kind), snapshot.percent)
    } else {
        status_text(kind)
    };
    let mut column = widget::column().push(widget::text::heading(headline));
    if snapshot.available {
        if snapshot.state == ChargeState::Charging && snapshot.time_to_full > 0 {
            let time = format_duration(snapshot.time_to_full);
            column = column.push(widget::text::caption(fl!("time-to-full", time = time)));
        } else if snapshot.time_to_empty > 0 {
            let time = format_duration(snapshot.time_to_empty);
            column = column.push(widget::text::caption(fl!("time-remaining", time = time)));
        }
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

fn charge_limit_section<'a>(
    mut content: widget::Column<'a, Message>,
    state: &'a AppModel,
) -> widget::Column<'a, Message> {
    let Some(limit) = state.snapshot.limit else {
        return content.push(padded_control(widget::text::caption(fl!(
            "limit-unsupported"
        ))));
    };
    let control = &state.control;
    let idle = control.pending.is_none();
    let shown = control.pending.map_or(limit.enabled, Write::limit_enabled);
    let status = if limit.enabled {
        fl!(
            "status-active",
            start = (i64::from(limit.start)),
            end = (i64::from(limit.end))
        )
    } else {
        fl!("status-limit-off")
    };
    content = content.push(label_row(
        fl!("label-cap"),
        widget::toggler(shown).on_toggle_maybe(idle.then_some(Message::SetLimit)),
    ));
    content = content.push(padded_control(widget::text::caption(status)));

    let button = if control.full_once {
        content = content.push(padded_control(widget::text::body(
            if control.restore_failed {
                fl!("restore-failed")
            } else {
                fl!(
                    "full-once-active",
                    percent = (state.snapshot.percent as i64)
                )
            },
        )));
        widget::button::standard(fl!("button-cancel"))
            .on_press_maybe(idle.then_some(Message::CancelFullOnce))
    } else {
        widget::button::standard(fl!("button-full-once"))
            .on_press_maybe((idle && limit.enabled).then_some(Message::StartFullOnce))
    };
    content.push(padded_control(button))
}

fn health_section<'a>(
    mut content: widget::Column<'a, Message>,
    state: &'a AppModel,
) -> widget::Column<'a, Message> {
    // Der Schalter ist zugleich die Überschrift des Abschnitts.
    content = content.push(label_row(
        fl!("label-health"),
        widget::toggler(state.config.show_health).on_toggle(Message::SetShowHealth),
    ));
    if !state.config.show_health {
        return content;
    }
    let details = if let Some(health) = state.snapshot.health() {
        widget::column()
            .push(widget::text::caption(format!(
                "{} · {}",
                health_grade_text(health.grade()),
                fl!(
                    "health-capacity",
                    capacity = (health.capacity_percent as i64)
                )
            )))
            .push(widget::text::caption(fl!(
                "health-note",
                design = (health.design_energy.round() as i64),
                full = (health.energy_full.round() as i64)
            )))
            .push(widget::text::caption(fl!(
                "health-cycles",
                count = (health.cycle_count as i64)
            )))
    } else {
        widget::column().push(widget::text::caption(fl!("no-battery")))
    };
    content.push(padded_control(details))
}

fn build_popup_content(state: &AppModel) -> Element<'_, Message> {
    let spacing = theme::active().cosmic().spacing;
    let config = &state.config;

    let mut content = widget::column()
        .padding([spacing.space_xxs, 0])
        .push(header_section(state))
        .push(divider());

    content = charge_limit_section(content, state);
    content = content.push(divider());

    // Anzeigeoptionen.
    content = content.push(label_row(
        fl!("label-show-percentage"),
        widget::toggler(config.show_percentage).on_toggle(Message::SetShowPercentage),
    ));
    let mut modes = widget::row().spacing(spacing.space_s);
    for (mode, label) in [
        (ColorMode::Status, fl!("color-status")),
        (ColorMode::Gradient, fl!("color-gradient")),
        (ColorMode::Mono, fl!("color-mono")),
    ] {
        modes = modes.push(widget::radio(
            widget::text::body(label),
            mode,
            Some(config.color_mode),
            Message::SetColorMode,
        ));
    }
    content = content.push(padded_control(
        widget::column()
            .spacing(spacing.space_xxs)
            .push(widget::text::body(fl!("label-color-mode")))
            .push(modes),
    ));
    content = content.push(label_row(
        fl!("label-warnings"),
        widget::toggler(config.warnings_enabled).on_toggle(Message::SetWarnings),
    ));
    content = content.push(label_row(
        fl!("label-a11y-badges"),
        widget::toggler(config.a11y_badges).on_toggle(Message::SetA11yBadges),
    ));
    content = content.push(label_row(
        fl!("label-high-contrast"),
        widget::toggler(config.a11y_high_contrast).on_toggle(Message::SetHighContrast),
    ));
    content = content.push(divider());

    content = health_section(content, state);
    content = content.push(divider());

    content = content.push(
        menu_button(widget::text::body(fl!("button-settings"))).on_press(Message::OpenSettings),
    );

    // Scrollbar nur, falls der Bildschirm zu niedrig ist.
    state
        .core
        .applet
        .popup_container(widget::scrollable(content))
        .into()
}
