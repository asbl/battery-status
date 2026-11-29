//! Akku-Fenster: Gesundheit und Verlauf.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::widget::canvas::Canvas;
use cosmic::iced::{Length, Size, Subscription};
use cosmic::prelude::*;
use cosmic::widget::{self, settings};
use std::time::Duration;

use super::chart::{Chart, Point2, downsample, nice_max};
use crate::app::health_grade_text;
use crate::fl;
use crate::history::{self, Capacity, Sample};
use crate::state::BatterySnapshot;
use crate::upower;

pub fn run() -> cosmic::iced::Result {
    cosmic::app::run::<Window>(Settings::default().size(Size::new(760.0, 820.0)), ())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    Hours3,
    Day,
    Week,
    Month,
}

impl Range {
    fn secs(self) -> u64 {
        match self {
            Self::Hours3 => 3 * 3600,
            Self::Day => 24 * 3600,
            Self::Week => 7 * 24 * 3600,
            Self::Month => 30 * 24 * 3600,
        }
    }
}

struct Window {
    core: Core,
    snapshot: BatterySnapshot,
    samples: Vec<Sample>,
    capacity: Vec<Capacity>,
    range: Range,
    now: u64,
}

#[derive(Debug, Clone)]
enum Message {
    Battery(BatterySnapshot),
    Range(Range),
    Reload,
}

fn clock(time: u64) -> String {
    local(time, "%H:%M")
}

fn date(time: u64) -> String {
    local(time, "%d.%m. %H:%M")
}

fn local(time: u64, format: &str) -> String {
    chrono::DateTime::from_timestamp(time as i64, 0).map_or(String::new(), |t| {
        t.with_timezone(&chrono::Local).format(format).to_string()
    })
}

impl Window {
    fn chart(
        &self,
        title: String,
        unit: &'static str,
        max: Option<f64>,
        value: impl Fn(&Sample) -> Option<f64>,
        shade: bool,
    ) -> Element<'_, Message> {
        let from = self.now.saturating_sub(self.range.secs());
        let points = downsample(
            self.samples.iter().filter_map(|s| {
                Some(Point2 {
                    time: s.time,
                    value: value(s)?,
                    shaded: shade && s.plugged_in,
                })
            }),
            from,
            self.now,
        );
        let max =
            max.unwrap_or_else(|| nice_max(points.iter().map(|p| p.value).fold(0.0, f64::max)));
        draw(
            title,
            Chart {
                from,
                to: self.now,
                max,
                max_gap: (self.range.secs() / 150).max(600),
                unit,
                time_format: if self.range.secs() > 24 * 3600 {
                    date
                } else {
                    clock
                },
                points,
            },
        )
    }

    fn health(&self) -> Element<'_, Message> {
        let mut section = settings::section().title(fl!("section-health"));
        let Some(health) = self.snapshot.health() else {
            return section
                .add(widget::text::body(fl!("status-no-battery")))
                .into();
        };
        for (label, value) in [
            (fl!("label-health-grade"), health_grade_text(health.grade())),
            (
                fl!("label-health-capacity"),
                format!("{:.1} %", health.capacity_percent),
            ),
            (
                fl!("label-health-now"),
                format!("{:.1} Wh", health.energy_full),
            ),
            (
                fl!("label-health-design"),
                format!("{:.1} Wh", health.design_energy),
            ),
            (fl!("label-health-cycles"), health.cycle_count.to_string()),
        ] {
            section = section.add(settings::item(label, widget::text::body(value)));
        }
        section.into()
    }

    fn capacity_trend(&self) -> Element<'_, Message> {
        let (Some(first), true) = (self.capacity.first(), self.capacity.len() >= 2) else {
            return widget::text::caption(fl!("capacity-collecting")).into();
        };
        let points: Vec<_> = self
            .capacity
            .iter()
            .map(|c| Point2 {
                time: c.time,
                value: c.full_wh,
                shaded: false,
            })
            .collect();
        let max = nice_max(points.iter().map(|p| p.value).fold(0.0, f64::max));
        draw(
            fl!("chart-capacity"),
            Chart {
                from: first.time,
                to: self.now,
                max,
                max_gap: u64::MAX,
                unit: "Wh",
                time_format: |t| local(t, "%d.%m.%y"),
                points,
            },
        )
    }
}

fn draw<'a>(title: String, chart: Chart) -> Element<'a, Message> {
    let mut column = widget::column().spacing(2).push(widget::text::body(title));
    if chart.points.is_empty() {
        column = column.push(widget::text::caption(fl!("chart-empty")));
    } else {
        column = column.push(
            Canvas::new(chart)
                .width(Length::Fill)
                .height(Length::Fixed(140.0)),
        );
    }
    column.into()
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
            snapshot: BatterySnapshot::unavailable(),
            samples: history::load_samples(),
            capacity: history::load_capacity(),
            range: Range::Day,
            now: history::now(),
        };
        window.set_header_title(fl!("title-battery"));
        let title = match window.core.main_window_id() {
            Some(id) => window.set_window_title(fl!("title-battery"), id),
            None => Task::none(),
        };
        let battery = Task::perform(upower::read_snapshot(), |s| {
            cosmic::Action::App(Message::Battery(s))
        });
        (window, Task::batch([title, battery]))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Battery(snapshot) => self.snapshot = snapshot,
            Message::Range(range) => self.range = range,
            Message::Reload => {
                self.samples = history::load_samples();
                self.capacity = history::load_capacity();
                self.now = history::now();
                return Task::perform(upower::read_snapshot(), |s| {
                    cosmic::Action::App(Message::Battery(s))
                });
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        cosmic::iced::time::every(Duration::from_secs(60)).map(|_| Message::Reload)
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::active().cosmic().spacing;
        let mut ranges = widget::row().spacing(spacing.space_xs);
        for (range, label) in [
            (Range::Hours3, fl!("range-3h")),
            (Range::Day, fl!("range-24h")),
            (Range::Week, fl!("range-7d")),
            (Range::Month, fl!("range-30d")),
        ] {
            let button = if range == self.range {
                widget::button::suggested(label)
            } else {
                widget::button::standard(label)
            };
            ranges = ranges.push(button.on_press(Message::Range(range)));
        }
        widget::scrollable(
            widget::column()
                .spacing(spacing.space_m)
                .padding(spacing.space_m)
                .width(Length::Fill)
                .push(self.health())
                .push(widget::text::caption(fl!("health-hint")))
                .push(self.capacity_trend())
                .push(widget::text::heading(fl!("section-history")))
                .push(ranges)
                .push(self.chart(
                    fl!("chart-charge"),
                    "%",
                    Some(100.0),
                    |s| Some(s.percent),
                    true,
                ))
                .push(self.chart(fl!("chart-power"), "W", None, |s| s.watts, false))
                .push(self.chart(fl!("chart-cpu"), "%", Some(100.0), |s| s.cpu, false))
                .push(self.chart(
                    fl!("chart-brightness"),
                    "%",
                    Some(100.0),
                    |s| s.brightness,
                    false,
                )),
        )
        .into()
    }
}
