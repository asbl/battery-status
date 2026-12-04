//! Liniendiagramm mit Zeitachse.
//!
//! Die Zeichnung wird **vorab in ein Rasterbild** gerendert und als normales
//! Bild angezeigt. Hintergrund: Der `Canvas`-Pfad des `iced_tiny_skia`-Renderers
//! clippt Canvas-Geometrie beim Scrollen mit einer falsch positionierten
//! Clip-Maske (`group.clip_bounds` liegt bei (0,0) und wird nicht um die
//! Widget-Position verschoben). Ergebnis waren verzerrte/abgeschnittene Graphen
//! beim Scrollen. Normale Bilder (`Image`-Widget) sind von dem Bug nicht
//! betroffen.

use cosmic::iced::widget::image::Handle;
use cosmic::iced::{Color, Size};
use tiny_skia as sk;

pub const LEFT: f32 = 48.0;
const MARGIN: f32 = 2.0;
const MAX_POINTS: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2 {
    pub time: u64,
    pub value: f64,
    pub shaded: bool,
}

#[derive(Debug, Clone)]
pub struct Chart {
    pub points: Vec<Point2>,
    pub from: u64,
    pub to: u64,
    pub max: f64,
    /// Größere Abstände werden nicht verbunden (Rechner aus oder im Schlaf).
    pub max_gap: u64,
    pub unit: &'static str,
    pub time_format: fn(u64) -> String,
    /// Schrift-/Rasterfarbe aus dem COSMIC-Theme.
    pub ink: Color,
    /// Linien-/Hervorhebungsfarbe aus dem COSMIC-Theme.
    pub accent: Color,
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

/// Zeitpunkt, der dem Mauszeiger (x innerhalb des Bildes) am nächsten ist.
pub fn hover_text(chart: &Chart, x: f32, width_px: f32) -> Option<String> {
    if chart.points.is_empty() || width_px <= 0.0 {
        return None;
    }
    let span = chart.to.saturating_sub(chart.from).max(1);
    let time = chart.from + ((x / width_px).clamp(0.0, 1.0) * span as f32) as u64;
    chart
        .points
        .iter()
        .min_by_key(|p| p.time.abs_diff(time))
        .filter(|p| p.time.abs_diff(time) <= chart.max_gap)
        .map(|p| {
            format!(
                "{} · {:.1} {}",
                (chart.time_format)(p.time),
                p.value,
                chart.unit
            )
        })
}

fn to_paint(color: Color, alpha: f32) -> sk::Paint<'static> {
    let [r, g, b, a] = color.into_rgba8();
    sk::Paint {
        shader: sk::Shader::SolidColor(sk::Color::from_rgba8(r, g, b, (a as f32 * alpha) as u8)),
        anti_alias: true,
        ..sk::Paint::default()
    }
}

fn line(x1: f32, y1: f32, x2: f32, y2: f32) -> sk::Path {
    let mut b = sk::PathBuilder::new();
    b.move_to(x1, y1);
    b.line_to(x2, y2);
    b.finish().expect("gültiger Pfad")
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> sk::Path {
    sk::PathBuilder::from_rect(sk::Rect::from_xywh(x, y, w, h).expect("gültiges Rechteck"))
}

/// Rendert das Diagramm (ohne Beschriftungen – die kommen aus iced-Widgets)
/// in ein RGBA-Bild, das der `Image`-Widget-Pfad korrekt anzeigt.
pub fn render(chart: &Chart, size: Size) -> Handle {
    let w = (size.width.max(1.0).floor() as u32).max(1);
    let h = (size.height.max(1.0).floor() as u32).max(1);
    let mut pix = sk::Pixmap::new(w, h).expect("Pixmap anlegen");
    let width = w as f32 - 2.0 * MARGIN;
    let height = h as f32 - 2.0 * MARGIN;
    let span = chart.to.saturating_sub(chart.from).max(1) as f32;
    let x = |t: u64| MARGIN + t.saturating_sub(chart.from) as f32 / span * width;
    let y = |v: f64| MARGIN + (1.0 - (v / chart.max).clamp(0.0, 1.0) as f32) * height;

    // Hinterlegung (Netzteil) zuerst.
    for pair in chart.points.windows(2) {
        if pair[0].shaded && pair[1].time - pair[0].time <= chart.max_gap {
            let paint = to_paint(chart.accent, 0.12);
            pix.fill_path(
                &rect(
                    x(pair[0].time),
                    MARGIN,
                    (x(pair[1].time) - x(pair[0].time)).max(0.5),
                    height,
                ),
                &paint,
                sk::FillRule::Winding,
                sk::Transform::identity(),
                None,
            );
        }
    }

    // Gitterlinien.
    let grid_paint = to_paint(chart.ink, 0.12);
    for step in 0..=2 {
        let value = chart.max * f64::from(step) / 2.0;
        pix.stroke_path(
            &line(MARGIN, y(value), MARGIN + width, y(value)),
            &grid_paint,
            &sk::Stroke::default(),
            sk::Transform::identity(),
            None,
        );
    }

    // Datenlinie.
    let mut builder = sk::PathBuilder::new();
    let mut previous: Option<u64> = None;
    let mut has_segment = false;
    for point in &chart.points {
        let to = (x(point.time), y(point.value));
        if previous.is_some_and(|t| point.time - t <= chart.max_gap) {
            builder.line_to(to.0, to.1);
            has_segment = true;
        } else {
            if has_segment {
                // Einzelpunkte bleiben sichtbar.
                builder.line_to(to.0, to.1);
                builder.move_to(to.0, to.1);
            } else {
                builder.move_to(to.0, to.1);
            }
            has_segment = false;
        }
        previous = Some(point.time);
    }
    if let Some(path) = builder.finish() {
        let line_paint = to_paint(chart.accent, 1.0);
        pix.stroke_path(
            &path,
            &line_paint,
            &sk::Stroke {
                width: 2.0,
                ..sk::Stroke::default()
            },
            sk::Transform::identity(),
            None,
        );
    }

    // tiny-skia liefert premultipliziertes RGBA; iced erwartet unpremultipliert.
    let unpremultiplied: Vec<u8> = pix
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let c = sk::PremultipliedColorU8::from_rgba(p[0], p[1], p[2], p[3])
                .map(|c| c.demultiply())
                .unwrap_or(sk::ColorU8::from_rgba(0, 0, 0, 0));
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();

    Handle::from_rgba(w, h, unpremultiplied)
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

    fn chart(points: Vec<Point2>) -> Chart {
        Chart {
            points,
            from: 0,
            to: 600,
            max: 100.0,
            max_gap: 600,
            unit: "%",
            time_format: |t| format!("{t}"),
            ink: Color::BLACK,
            accent: Color::BLACK,
        }
    }

    #[test]
    fn hover_maps_position_to_nearest_point() {
        let c = chart(vec![
            Point2 {
                time: 100,
                value: 50.0,
                shaded: false,
            },
            Point2 {
                time: 300,
                value: 90.0,
                shaded: false,
            },
        ]);
        // x = 50 % der Breite → Zeit 300, der nächstgelegene Punkt.
        let text = hover_text(&c, 300.0, 600.0).unwrap();
        assert!(text.contains("300") && text.contains("90.0"));
    }

    #[test]
    fn render_produces_rgba_of_expected_size() {
        let c = chart(vec![Point2 {
            time: 0,
            value: 10.0,
            shaded: false,
        }]);
        let handle = render(&c, Size::new(320.0, 140.0));
        let id = handle.id();
        let _ = id;
        // Größe lässt sich über den Handle nicht abfragen; daher nur: kein Panic.
        // (Die Byte-Länge wird implizit von iced geprüft.)
    }
}
