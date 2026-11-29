//! Liniendiagramm mit Zeitachse und Wertanzeige unter dem Mauszeiger.

use cosmic::iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text, event};
use cosmic::iced::{Color, Point, Rectangle, Size, alignment, mouse};

const LEFT: f32 = 40.0;
const RIGHT: f32 = 8.0;
const TOP: f32 = 18.0;
const BOTTOM: f32 = 18.0;
const MAX_POINTS: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2 {
    pub time: u64,
    pub value: f64,
    pub shaded: bool,
}

pub struct Chart {
    pub points: Vec<Point2>,
    pub from: u64,
    pub to: u64,
    pub max: f64,
    /// Größere Abstände werden nicht verbunden (Rechner aus oder im Schlaf).
    pub max_gap: u64,
    pub unit: &'static str,
    pub time_format: fn(u64) -> String,
}

/// Mittelt auf höchstens `MAX_POINTS` Zeitfenster.
pub fn downsample(points: impl Iterator<Item = Point2>, from: u64, to: u64) -> Vec<Point2> {
    let width = (to.saturating_sub(from) / MAX_POINTS).max(1);
    let mut out: Vec<Point2> = Vec::new();
    let (mut bucket, mut count) = (u64::MAX, 0.0);
    for p in points.filter(|p| p.time >= from && p.time <= to) {
        let b = (p.time - from) / width;
        match out.last_mut() {
            Some(last) if b == bucket => {
                count += 1.0;
                last.value += (p.value - last.value) / count;
                last.shaded |= p.shaded;
            }
            _ => {
                bucket = b;
                count = 1.0;
                out.push(p);
            }
        }
    }
    out
}

/// "Schöne" Obergrenze für die y-Achse.
pub fn nice_max(value: f64) -> f64 {
    [10.0, 20.0, 50.0, 100.0, 200.0, 500.0]
        .into_iter()
        .find(|&m| value <= m)
        .unwrap_or(value)
}

impl<Message> canvas::Program<Message, cosmic::Theme, cosmic::Renderer> for Chart {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> (event::Status, Option<Message>) {
        match event {
            // Neu zeichnen, damit der Wert dem Zeiger folgt.
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                (event::Status::Captured, None)
            }
            _ => (event::Status::Ignored, None),
        }
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &cosmic::Renderer,
        theme: &cosmic::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry<cosmic::Renderer>> {
        let cosmic = theme.cosmic();
        let ink: Color = cosmic.background.on.into();
        let muted = Color { a: 0.65, ..ink };
        let grid = Color { a: 0.15, ..ink };
        let accent: Color = cosmic.accent_color().into();

        let mut frame = Frame::new(renderer, bounds.size());
        let width = (bounds.width - LEFT - RIGHT).max(1.0);
        let height = (bounds.height - TOP - BOTTOM).max(1.0);
        let span = self.to.saturating_sub(self.from).max(1) as f32;
        let x = |t: u64| LEFT + t.saturating_sub(self.from) as f32 / span * width;
        let y = |v: f64| TOP + (1.0 - (v / self.max).clamp(0.0, 1.0) as f32) * height;
        let label = |content: String, position: Point, align: alignment::Horizontal| Text {
            content,
            position,
            color: muted,
            size: 11.0.into(),
            horizontal_alignment: align,
            ..Text::default()
        };
        let line = |a: Point, b: Point| {
            Path::new(|p| {
                p.move_to(a);
                p.line_to(b);
            })
        };

        // Hinterlegung zuerst, damit Gitter und Linie darüber liegen.
        for pair in self.points.windows(2) {
            if pair[0].shaded && pair[1].time - pair[0].time <= self.max_gap {
                frame.fill_rectangle(
                    Point::new(x(pair[0].time), TOP),
                    Size::new(x(pair[1].time) - x(pair[0].time), height),
                    Color { a: 0.12, ..accent },
                );
            }
        }
        for step in 0..=2 {
            let value = self.max * f64::from(step) / 2.0;
            frame.stroke(
                &line(
                    Point::new(LEFT, y(value)),
                    Point::new(LEFT + width, y(value)),
                ),
                Stroke::default().with_color(grid).with_width(1.0),
            );
            frame.fill_text(label(
                format!("{value:.0}"),
                Point::new(LEFT - 6.0, y(value) - 7.0),
                alignment::Horizontal::Right,
            ));
        }
        for step in 0..=3u64 {
            let time = self.from + self.to.saturating_sub(self.from) * step / 3;
            let align = match step {
                0 => alignment::Horizontal::Left,
                3 => alignment::Horizontal::Right,
                _ => alignment::Horizontal::Center,
            };
            frame.fill_text(label(
                (self.time_format)(time),
                Point::new(x(time), TOP + height + 3.0),
                align,
            ));
        }

        let path = Path::new(|p| {
            let mut previous: Option<u64> = None;
            for point in &self.points {
                let to = Point::new(x(point.time), y(point.value));
                if previous.is_some_and(|t| point.time - t <= self.max_gap) {
                    p.line_to(to);
                } else {
                    p.move_to(to);
                    // Einzelwerte sichtbar halten.
                    p.line_to(Point::new(to.x + 1.0, to.y));
                    p.move_to(to);
                }
                previous = Some(point.time);
            }
        });
        frame.stroke(&path, Stroke::default().with_color(accent).with_width(2.0));

        if let Some(position) = cursor.position_in(bounds) {
            let time = self.from + (((position.x - LEFT) / width).clamp(0.0, 1.0) * span) as u64;
            if let Some(p) = self
                .points
                .iter()
                .min_by_key(|p| p.time.abs_diff(time))
                .filter(|p| p.time.abs_diff(time) <= self.max_gap)
            {
                frame.stroke(
                    &line(
                        Point::new(x(p.time), TOP),
                        Point::new(x(p.time), TOP + height),
                    ),
                    Stroke::default().with_color(muted).with_width(1.0),
                );
                frame.fill_text(Text {
                    color: ink,
                    ..label(
                        format!(
                            "{} · {:.1} {}",
                            (self.time_format)(p.time),
                            p.value,
                            self.unit
                        ),
                        Point::new(LEFT + width, 0.0),
                        alignment::Horizontal::Right,
                    )
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsample_averages_and_filters_range() {
        let points = (0..6000).map(|t| Point2 {
            time: t,
            value: (t % 10) as f64,
            shaded: false,
        });
        let out = downsample(points, 0, 6000);
        assert_eq!(out.len(), 600);
        assert!((out[0].value - 4.5).abs() < 1e-9);
        assert!(downsample(out.into_iter(), 7000, 8000).is_empty());
    }
}
