//! Einstellungsfenster. Das Applet übernimmt Änderungen über die Config-Datei.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Length, Size};
use cosmic::prelude::*;
use cosmic::widget::{self, settings};

use crate::config::{ColorMode, Config};
use crate::fl;

pub fn run() -> cosmic::iced::Result {
    cosmic::app::run::<Window>(Settings::default().size(Size::new(520.0, 600.0)), ())
}

struct Window {
    core: Core,
    config: Config,
}

#[derive(Debug, Clone)]
enum Message {
    ShowPercentage(bool),
    Color(ColorMode),
    Warnings(bool),
    ChargeWarnings(bool),
    Badges(bool),
    HighContrast(bool),
    PowerSettings,
}

impl cosmic::Application for Window {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "com.github.battery-status";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, (): ()) -> (Self, Task<Message>) {
        let mut window = Window {
            core,
            config: Config::load(),
        };
        window.set_header_title(fl!("title-settings"));
        let task = match window.core.main_window_id() {
            Some(id) => window.set_window_title(fl!("title-settings"), id),
            None => Task::none(),
        };
        (window, task)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let change: Box<dyn FnOnce(&mut Config)> = match message {
            Message::ShowPercentage(v) => Box::new(move |c| c.show_percentage = v),
            Message::Color(v) => Box::new(move |c| c.color_mode = v),
            Message::Warnings(v) => Box::new(move |c| c.warnings_enabled = v),
            Message::ChargeWarnings(v) => Box::new(move |c| c.charge_warnings = v),
            Message::Badges(v) => Box::new(move |c| c.a11y_badges = v),
            Message::HighContrast(v) => Box::new(move |c| c.a11y_high_contrast = v),
            Message::PowerSettings => {
                // Eigener Thread wartet, damit kein Zombie-Prozess bleibt.
                std::thread::spawn(|| {
                    std::process::Command::new("cosmic-settings")
                        .arg("power")
                        .status()
                });
                return Task::none();
            }
        };
        self.config = Config::update(change);
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let c = &self.config;
        let spacing = cosmic::theme::active().cosmic().spacing;
        let toggle = |label: String, on: bool, message: fn(bool) -> Message| {
            settings::item(label, widget::toggler(on).on_toggle(message))
        };
        let mut display = settings::section()
            .title(fl!("section-display"))
            .add(toggle(
                fl!("label-show-percentage"),
                c.show_percentage,
                Message::ShowPercentage,
            ));
        for (mode, label) in [
            (ColorMode::Status, fl!("color-status")),
            (ColorMode::Gradient, fl!("color-gradient")),
            (ColorMode::Mono, fl!("color-mono")),
        ] {
            display = display.add(settings::item(
                format!("{}: {label}", fl!("label-color-mode")),
                widget::radio("", mode, Some(c.color_mode), Message::Color),
            ));
        }
        display = display
            .add(toggle(
                fl!("label-a11y-badges"),
                c.a11y_badges,
                Message::Badges,
            ))
            .add(toggle(
                fl!("label-high-contrast"),
                c.a11y_high_contrast,
                Message::HighContrast,
            ));
        let warnings = settings::section()
            .title(fl!("section-warnings"))
            .add(toggle(
                fl!("label-warnings"),
                c.warnings_enabled,
                Message::Warnings,
            ))
            .add(settings::item(
                fl!("label-charge-warnings"),
                widget::toggler(c.warnings_enabled && c.charge_warnings).on_toggle_maybe(
                    c.warnings_enabled
                        .then_some(Message::ChargeWarnings as fn(bool) -> Message),
                ),
            ));

        widget::scrollable(
            widget::column()
                .spacing(spacing.space_m)
                .padding(spacing.space_m)
                .width(Length::Fill)
                .push(display)
                .push(warnings)
                .push(
                    widget::button::standard(fl!("button-power-settings"))
                        .on_press(Message::PowerSettings),
                ),
        )
        .into()
    }
}
