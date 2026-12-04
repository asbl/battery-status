//! Akku-Fenster: Gesundheit und Verlauf.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::widget::image::Handle;
use cosmic::iced::{ContentFit, Length, Size, Subscription, alignment};
use cosmic::prelude::*;
use cosmic::widget::{self, settings};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use super::chart::{self, Chart, LEFT, Point2, downsample, nice_max};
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

    fn id(self) -> u64 {
        match self {
            Self::Hours3 => 0,
            Self::Day => 1,
            Self::Week => 2,
            Self::Month => 3,
        }
    }
}

/// Cache-Schlüssel: (Chart-Id, von, bis, Breite, Höhe, max als Bits).
type CacheKey = (u64, u64, u64, u32, u32, u64);

struct Window {
    core: Core,
    snapshot: BatterySnapshot,
    samples: Vec<Sample>,
    capacity: Vec<Capacity>,
    range: Range,
    now: u64,
    width: f32,
    hover: Option<(u64, String)>,
    /// Gerenderte Diagramme, damit Hover/Scrollen keine Neu-Renderings auslöst.
    chart_cache: RefCell<HashMap<CacheKey, Handle>>,
}

#[derive(Debug, Clone)]
enum Message {
    Battery(BatterySnapshot),
    Range(Range),
    Reload,
    Resized(f32),
    Hover {
        id: u64,
        x: f32,
        width_px: f32,
        chart: Chart,
    },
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
    fn colors(&self) -> (cosmic::iced::Color, cosmic::iced::Color) {
        let theme = cosmic::theme::active();
        (
            theme.cosmic().background.on.into(),
            theme.cosmic().accent_color().into(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn chart(
        &self,
        id: u64,
        title: String,
        unit: &'static str,
        max: Option<f64>,
        value: impl Fn(&Sample) -> Option<f64>,
        shade: bool,
        from: u64,
        to: u64,
        gap: u64,
        time_format: fn(u64) -> String,
    ) -> Element<'_, Message> {
        let points = downsample(
            self.samples.iter().filter_map(|s| {
                Some(Point2 {
                    time: s.time,
                    value: value(s)?,
                    shaded: shade && s.plugged_in,
                })
            }),
            from,
            to,
        );
        let max =
            max.unwrap_or_else(|| nice_max(points.iter().map(|p| p.value).fold(0.0, f64::max)));
        let (ink, accent) = self.colors();
        self.chart_ui(
            id,
            title,
            Chart {
                from,
                to,
                max,
                max_gap: gap,
                unit,
                time_format,
                ink,
                accent,
                points,
            },
        )
    }

    /// Diagramm: links Wertbeschriftung, rechts das gerenderte Bild,
    /// darunter Zeitbeschriftung. Beim Hover erscheint der Wert als Text.
    fn chart_ui(&self, id: u64, title: String, chart: Chart) -> Element<'_, Message> {
        let mut column = widget::column().spacing(2).push(widget::text::body(title));
        if let Some((hover_id, text)) = &self.hover
            && *hover_id == id
        {
            column = column.push(widget::text::caption(text.clone()));
        }
        if chart.points.is_empty() {
            return column
                .push(widget::text::caption(fl!("chart-empty")))
                .into();
        }

        let spacing = cosmic::theme::active().cosmic().spacing;
        let plot_h = 140.0;
        // Etwas schmaler als das Fenster, damit die Anzeige nie hochskaliert wird.
        let plot_w = (self.width - 2.0 * f32::from(spacing.space_m) - LEFT - 24.0).max(120.0);
        let key = (
            id,
            chart.from,
            chart.to,
            plot_w as u32,
            plot_h as u32,
            chart.max.to_bits(),
        );
        let handle = self
            .chart_cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| chart::render(&chart, Size::new(plot_w, plot_h)))
            .clone();

        let image = widget::Image::new(handle)
            .content_fit(ContentFit::Fill)
            .height(Length::Fixed(plot_h));
        let width_px = plot_w;
        let chart_clone = chart.clone();
        let area = widget::MouseArea::new(image).on_move(move |position| Message::Hover {
            id,
            x: position.x,
            width_px,
            chart: chart_clone.clone(),
        });

        // y-Achsen-Beschriftung (oben, Mitte, unten).
        let label = |value: f64| {
            widget::text::caption(format!("{value:.0}"))
                .align_x(alignment::Horizontal::Right)
                .width(Length::Fill)
        };
        let gutter = widget::column()
            .width(Length::Fixed(LEFT - 6.0))
            .height(Length::Fixed(plot_h))
            .push(label(chart.max))
            .push(widget::Space::with_height(Length::Fill))
            .push(label(chart.max / 2.0))
            .push(widget::Space::with_height(Length::Fill))
            .push(label(0.0));

        // Zeitachse: vier Zeitpunkte gleichmäßig verteilt.
        let mut time_row = widget::row();
        for step in 0..=3u64 {
            if step > 0 {
                time_row = time_row.push(widget::Space::with_width(Length::Fill));
            }
            let time = chart.from + chart.to.saturating_sub(chart.from) * step / 3;
            time_row = time_row.push(widget::text::caption((chart.time_format)(time)));
        }

        column
            .push(
                widget::row()
                    .spacing(6)
                    .push(gutter)
                    .push(area)
                    .align_y(alignment::Vertical::Center),
            )
            .push(time_row)
            .into()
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
        let (ink, accent) = self.colors();
        self.chart_ui(
            4,
            fl!("chart-capacity"),
            Chart {
                from: first.time,
                to: self.now,
                max,
                max_gap: u64::MAX,
                unit: "Wh",
                time_format: |t| local(t, "%d.%m.%y"),
                ink,
                accent,
                points,
            },
        )
    }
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
            width: 760.0,
            hover: None,
            chart_cache: RefCell::new(HashMap::new()),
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
            Message::Range(range) => {
                self.range = range;
                self.hover = None;
            }
            Message::Resized(width) => {
                self.width = width;
                self.chart_cache.borrow_mut().clear();
            }
            Message::Hover {
                id,
                x,
                width_px,
                chart,
            } => {
                self.hover = chart::hover_text(&chart, x, width_px).map(|text| (id, text));
            }
            Message::Reload => {
                self.samples = history::load_samples();
                self.capacity = history::load_capacity();
                self.now = history::now();
                // Der Cache-Schlüssel enthält die Daten nicht; nach neuen Daten leeren.
                self.chart_cache.borrow_mut().clear();
                return Task::perform(upower::read_snapshot(), |s| {
                    cosmic::Action::App(Message::Battery(s))
                });
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let reload = cosmic::iced::time::every(Duration::from_secs(60)).map(|_| Message::Reload);
        let resized = cosmic::iced::event::listen_with(|event, _status, _id| match event {
            cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(size)) => {
                Some(Message::Resized(size.width))
            }
            _ => None,
        });
        Subscription::batch([reload, resized])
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
        let from = self.now.saturating_sub(self.range.secs());
        let gap = (self.range.secs() / 150).max(600);
        let time_format = if self.range.secs() > 24 * 3600 {
            date
        } else {
            clock
        };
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
                    self.range.id(),
                    fl!("chart-charge"),
                    "%",
                    Some(100.0),
                    |s| Some(s.percent),
                    true,
                    from,
                    self.now,
                    gap,
                    time_format,
                ))
                .push(self.chart(
                    self.range.id() + 10,
                    fl!("chart-power"),
                    "W",
                    None,
                    |s| s.watts,
                    false,
                    from,
                    self.now,
                    gap,
                    time_format,
                ))
                .push(self.chart(
                    self.range.id() + 20,
                    fl!("chart-cpu"),
                    "%",
                    Some(100.0),
                    |s| s.cpu,
                    false,
                    from,
                    self.now,
                    gap,
                    time_format,
                ))
                .push(self.chart(
                    self.range.id() + 30,
                    fl!("chart-brightness"),
                    "%",
                    Some(100.0),
                    |s| s.brightness,
                    false,
                    from,
                    self.now,
                    gap,
                    time_format,
                )),
        )
        .into()
    }
}
