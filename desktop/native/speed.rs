//! Short in-memory transfer history and the chart drawn from it. Samples come
//! from Core speed events, so an idle app schedules no timers or redraws.
use gpui::{prelude::*, *};
use std::{collections::VecDeque, time::Instant};

/// One sample per second, covering the last minute.
pub const SPEED_SAMPLES: usize = 60;
/// Event delivery may skip a beat. Longer gaps are real pauses in the transfer.
const HELD_SECONDS: u64 = 3;

#[derive(Default)]
pub struct SpeedHistory {
    samples: VecDeque<u64>,
    last: Option<Instant>,
}

impl SpeedHistory {
    pub fn record(&mut self, value: u64, now: Instant) {
        let elapsed = self
            .last
            .map_or(1, |last| now.saturating_duration_since(last).as_secs());
        if elapsed == 0 {
            // Several tasks report within the same second; keep the newest total.
            if let Some(latest) = self.samples.back_mut() {
                *latest = value;
            }
            return;
        }
        let gap = if elapsed <= HELD_SECONDS {
            self.samples.back().copied().unwrap_or(0)
        } else {
            0
        };
        for _ in 1..elapsed.min(SPEED_SAMPLES as u64) {
            self.push(gap);
        }
        self.push(value);
        self.last = Some(now);
    }
    fn push(&mut self, value: u64) {
        if self.samples.len() == SPEED_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
    }
    pub fn samples(&self) -> Vec<u64> {
        self.samples.iter().copied().collect()
    }
    pub fn peak(&self) -> u64 {
        self.samples.iter().copied().max().unwrap_or(0)
    }
}

/// Map a pointer position to the age (in samples) of the nearest drawn value.
pub fn sample_age(x: Pixels, bounds: Bounds<Pixels>, samples: usize) -> Option<usize> {
    if samples == 0 || bounds.size.width <= px(0.) {
        return None;
    }
    let step = (bounds.size.width - px(EDGE)) / (SPEED_SAMPLES - 1) as f32;
    let age = ((bounds.right() - px(EDGE) - x) / step).round().max(0.) as usize;
    Some(age.min(samples - 1))
}

/// Space that keeps the newest marker inside the plot.
const EDGE: f32 = 5.;

pub struct SpeedChart {
    pub samples: Vec<u64>,
    pub color: Hsla,
    pub surface: Hsla,
    pub guide: Hsla,
    /// Age of the sample under the pointer, newest first.
    pub marked: Option<usize>,
    pub live: bool,
}

impl SpeedChart {
    /// A single series on one zero-based axis. The newest sample stays at the
    /// right edge, so a young transfer grows leftwards instead of stretching.
    pub fn render(self) -> Canvas<()> {
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let baseline = bounds.bottom() - px(1.);
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left(), baseline),
                        size(bounds.size.width, px(1.)),
                    ),
                    self.guide,
                ));
                if self.samples.is_empty() {
                    return;
                }
                let peak = self.samples.iter().copied().max().unwrap_or(0).max(1);
                let step = (bounds.size.width - px(EDGE)) / (SPEED_SAMPLES - 1) as f32;
                let height = (bounds.size.height - px(EDGE + 1.)).max(px(0.));
                let last = self.samples.len() - 1;
                let at = |index: usize| {
                    point(
                        bounds.right() - px(EDGE) - step * (last - index) as f32,
                        baseline - height * (self.samples[index] as f64 / peak as f64) as f32,
                    )
                };
                let trace = |path: &mut PathBuilder| {
                    for index in 1..=last {
                        let (from, to) = (at(index - 1), at(index));
                        // Level control points ease between samples without
                        // overshooting a measured value.
                        let middle = (from.x + to.x) / 2.;
                        path.cubic_bezier_to(to, point(middle, from.y), point(middle, to.y));
                    }
                };
                if last > 0 {
                    let mut area = PathBuilder::fill();
                    area.move_to(point(at(0).x, baseline));
                    area.line_to(at(0));
                    trace(&mut area);
                    area.line_to(point(at(last).x, baseline));
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(
                            path,
                            linear_gradient(
                                180.,
                                linear_color_stop(self.color.opacity(0.20), 0.),
                                linear_color_stop(self.color.opacity(0.02), 1.),
                            ),
                        );
                    }
                    let mut line = PathBuilder::stroke(px(2.));
                    line.move_to(at(0));
                    trace(&mut line);
                    if let Ok(path) = line.build() {
                        window.paint_path(path, self.color);
                    }
                }
                let marked = self.marked.map(|age| last.saturating_sub(age));
                if let Some(index) = marked {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(at(index).x, bounds.top()),
                            size(px(1.), bounds.size.height),
                        ),
                        self.guide,
                    ));
                }
                if let Some(index) = marked.or(self.live.then_some(last)) {
                    let radius = px(5.);
                    window.paint_quad(quad(
                        Bounds::centered_at(at(index), size(radius * 2., radius * 2.)),
                        radius,
                        self.color,
                        px(2.),
                        self.surface,
                        BorderStyle::default(),
                    ));
                }
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::{SPEED_SAMPLES, SpeedHistory, sample_age};
    use gpui::{Bounds, point, px, size};
    use std::time::{Duration, Instant};

    #[test]
    fn history_keeps_one_sample_per_second_and_shows_pauses() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut history = SpeedHistory::default();
        history.record(10, at(0));
        history.record(30, at(400));
        assert_eq!(history.samples(), [30]);
        // A late event holds the previous value instead of drawing a false dip.
        history.record(50, at(2100));
        assert_eq!(history.samples(), [30, 30, 50]);
        // A real pause returns to zero.
        history.record(40, at(7200));
        assert_eq!(history.samples(), [30, 30, 50, 0, 0, 0, 0, 40]);
        assert_eq!(history.peak(), 50);
        history.record(5, at(3_600_000));
        assert_eq!(history.samples().len(), SPEED_SAMPLES);
        assert_eq!(history.peak(), 5);
    }

    #[test]
    fn pointer_maps_to_recorded_samples_only() {
        let bounds = Bounds::new(point(px(100.), px(0.)), size(px(595.), px(80.)));
        assert_eq!(sample_age(px(690.), bounds, 10), Some(0));
        assert_eq!(sample_age(px(670.), bounds, 10), Some(2));
        assert_eq!(sample_age(px(100.), bounds, 10), Some(9));
        assert_eq!(sample_age(px(100.), bounds, 60), Some(59));
        assert_eq!(sample_age(px(400.), bounds, 0), None);
    }
}
