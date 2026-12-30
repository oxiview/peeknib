//! Display-clock scrolling. Relative moves retain the remaining distance
//! independently of any layout corrections made while shaping new rows.
use super::{Body, Canvas, Preview, Rect, Result};
use std::time::Duration;

#[derive(Default)]
struct Axis {
    left: f64,
    velocity: f64,
    seconds: f64,
}

impl Axis {
    fn start(&mut self, distance: f64, seconds: f64, initial_slope: f64) {
        if distance.abs() < 1e-6 {
            *self = Self::default();
            return;
        }
        // A repeat inherits velocity. A reversal discards the old momentum.
        let slope = if self.velocity * distance > 0. {
            (self.velocity * seconds / distance).min(2.5)
        } else {
            initial_slope
        };
        self.left = distance;
        self.velocity = slope * distance / seconds;
        self.seconds = seconds;
    }

    fn accumulate(&mut self, delta: f64, position: f64, limit: f64, signed: bool, seconds: f64) {
        if delta == 0. {
            return;
        }
        let pending = if self.left * delta > 0. {
            self.left
        } else {
            0.
        };
        let target = (position + pending + delta).clamp(if signed { -limit } else { 0. }, limit);
        self.start(target - position, seconds, 1.55);
    }

    // Evaluate the remaining cubic Hermite segment with zero terminal speed.
    // Unlike fixed per-frame lerps this settles on the same frame deadline at
    // 60 and 120 Hz, and does not overshoot when a frame is skipped.
    fn advance(&mut self, dt: f64) -> f64 {
        if self.seconds <= 0. || dt <= 0. {
            return 0.;
        }
        if dt >= self.seconds || self.left.abs() < 0.15 {
            return std::mem::take(self).left;
        }
        let t = dt / self.seconds;
        let slope = (self.velocity * self.seconds / self.left).clamp(0., 3.);
        let step = self.left * (t * t * (3. - 2. * t) + slope * t * (1. - t).powi(2));
        self.velocity = self.left / self.seconds * (1. - t) * (6. * t + slope * (1. - 3. * t));
        self.left -= step;
        self.seconds -= dt;
        step
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Destination {
    Top,
    Bottom,
    Row(usize),
}

// Crossing thousands of rows in 200 ms would draw a completely unrelated
// page on each frame. Slide the two endpoint viewports past one another.
struct Slide {
    first: usize,
    within: f64,
    distance: f64,
}

#[derive(Default)]
pub(crate) struct ScrollMotion {
    x: Axis,
    y: Axis,
    destination: Option<Destination>,
    slide: Option<Slide>,
    last: Option<Duration>,
    pub reduced: bool,
}
impl ScrollMotion {
    pub fn cancel(&mut self) {
        *self = Self {
            reduced: self.reduced,
            ..Default::default()
        };
    }
    pub fn active(&self) -> bool {
        self.x.seconds > 0. || self.y.seconds > 0.
    }

    pub fn by(&mut self, v: &mut Preview, dx: f64, dy: f64, wheel: bool) {
        if self.reduced || v.view_height == 0. {
            self.cancel();
            v.scroll(dx, dy);
            return;
        }
        if !self.active() {
            self.last = None;
        }
        if self.destination.take().is_some() {
            self.slide = None;
            self.y = Axis::default();
        }
        let seconds = if wheel {
            0.098
        } else {
            let pages = (dy.abs() / v.view_height).min(1.);
            0.102 + 0.110 * pages.sqrt()
        };
        self.x.accumulate(dx, v.x, v.max_x, v.image(), seconds);
        self.y.accumulate(dy, v.y, v.max_y, v.image(), seconds);
    }

    pub fn edge(&mut self, v: &mut Preview, bottom: bool) {
        if v.image() || self.reduced || v.view_height == 0. {
            self.cancel();
            if bottom {
                v.end()
            } else {
                v.scroll(0., -v.y)
            }
            return;
        }
        self.seek(
            v,
            if bottom {
                Destination::Bottom
            } else {
                Destination::Top
            },
        );
    }

    /// Run the usual navigation operation first to resolve folds, source
    /// lines and search matches. Defer only the viewport movement.
    pub fn navigate(&mut self, v: &mut Preview, action: impl FnOnce(&mut Preview)) {
        let (y, first) = (v.y, v.first);
        if let Some(Destination::Row(i)) = self.destination {
            v.active = i;
        }
        action(v);
        let target = v.active;
        if self.reduced || v.view_height == 0. || v.image() || v.y == y {
            self.cancel();
            return;
        }
        v.anchor = None;
        v.first = first;
        v.y = y;
        self.seek(v, Destination::Row(target));
    }

    fn remaining(v: &Preview, dest: Destination) -> f64 {
        let y = match dest {
            Destination::Top => 0.,
            Destination::Bottom => v.max_y,
            Destination::Row(i) if matches!(v.body(), Some(Body::Grid(_))) => i as f64 * super::ROW,
            Destination::Row(0) => 0.,
            Destination::Row(i) => v.offset(i),
        };
        y.min(v.max_y) - v.y
    }
    fn seek(&mut self, v: &mut Preview, dest: Destination) {
        if self.destination == Some(dest) && self.active() {
            return;
        }
        let distance = Self::remaining(v, dest);
        if distance.abs() < 1. {
            self.cancel();
            Self::land(v, dest);
            return;
        }
        let pages = distance.abs() / v.view_height;
        if !self.active() {
            self.last = None
        }
        self.destination = Some(dest);
        self.slide = None;
        if pages > 2. {
            let travel = v.view_height.copysign(distance);
            self.slide = Some(Slide {
                first: v.first,
                within: v.y - v.offset(v.first),
                distance: travel,
            });
            self.y.start(travel, 0.235, 1.);
        } else {
            self.y
                .start(distance, 0.130 + 0.14 * (pages / 2.).sqrt(), 1.2);
        }
    }

    fn land(v: &mut Preview, dest: Destination) {
        match dest {
            Destination::Top => v.scroll(0., -v.y),
            Destination::Bottom => v.end(),
            Destination::Row(i) => v.jump(i),
        }
    }

    pub fn render(&self, v: &mut Preview, c: &mut Canvas, r: Rect) -> Result {
        let (Some(slide), Some(dest)) = (&self.slide, self.destination) else {
            return v.render(c, r);
        };
        let t = (1. - self.y.left / slide.distance).clamp(0., 1.);
        let height = r.size().height();
        let travel = height.copysign(slide.distance);
        let shift = c.snap(travel * t).clamp(-height, height);
        if shift == 0. {
            return v.render(c, r);
        }
        if shift.abs() >= height {
            Self::land(v, dest);
            return v.render(c, r);
        }
        let from = |v: &mut Preview| {
            v.y = (v.offset(slide.first) + slide.within).clamp(0., v.max_y);
            v.first = slide.first;
            v.active = v.first;
            v.follow_first = false;
            v.reveal_active();
        };
        from(v);
        v.render_slice(c, r, -shift)?;
        Self::land(v, dest);
        v.render_slice(c, r, travel - shift)?;
        let end = v.y;
        let start = (v.offset(slide.first) + slide.within).clamp(0., v.max_y);
        if t < 0.5 {
            from(v);
        }
        v.scrollbar(c, r, start + (end - start) * t)
    }

    pub fn frame(&mut self, v: &mut Preview, at: Duration, interval: Duration) -> bool {
        if !self.active() {
            return false;
        }
        let dt = self.last.map_or(interval, |last| at.saturating_sub(last));
        if dt.is_zero() {
            return false;
        }
        self.last = Some(at);
        if self.slide.is_none()
            && let Some(dest) = self.destination
        {
            // Late measurement may move the destination during the flight.
            self.y.left = Self::remaining(v, dest);
        }
        let dx = self.x.advance(dt.as_secs_f64());
        let dy = self.y.advance(dt.as_secs_f64());
        v.scroll(dx, if self.slide.is_some() { 0. } else { dy });
        if self.y.seconds == 0.
            && let Some(dest) = self.destination.take()
        {
            self.slide = None;
            Self::land(v, dest)
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equal_elapsed_time_at_60_and_120_hz_produces_the_same_offset() {
        let run = |hz: u32| {
            let mut view = Preview {
                view_height: 800.,
                max_y: 100_000.,
                ..Preview::new()
            };
            let mut motion = ScrollMotion::default();
            motion.by(&mut view, 0., 768., false);
            let mut samples = Vec::new();
            let interval = Duration::from_secs_f64(1. / hz as f64);
            for n in 1..=hz / 4 {
                let at = Duration::from_secs_f64(n as f64 / hz as f64);
                let before = view.y;
                motion.frame(&mut view, at, interval);
                assert!(view.y >= before && view.y <= 768. + 1e-6);
                if n % (hz / 60) == 0 {
                    samples.push(view.y)
                }
            }
            assert!(!motion.active());
            assert!((view.y - 768.).abs() < 1e-6);
            samples
        };
        for (a, b) in run(60).into_iter().zip(run(120)) {
            assert!((a - b).abs() < 0.001)
        }
    }
}
