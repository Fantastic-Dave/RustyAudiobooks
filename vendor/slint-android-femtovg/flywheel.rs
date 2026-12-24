//! Works out how fast a flick was, and lets quick, repeated flicks build up speed.
//!
//! The toolkit judges a flick almost entirely by its last few milliseconds. Real fingers slow a
//! little as they lift, and screens deliver those last samples unevenly, so it often decided that
//! a proper flick had no speed at all and the list stopped dead. This looks at the whole end of
//! the gesture instead, and hands the toolkit a short, perfectly even run of samples at the speed
//! it found.

/// How much faster each flick in a row counts as.
const GAIN: [f32; 6] = [1.25, 1.9, 2.9, 4.2, 5.6, 7.];
const MS: i64 = 1_000_000;
/// A slower gesture than this is a drag: it may still glide, but it doesn't build up speed.
const QUICK: i64 = 350 * MS;
/// A finger still for this long before lifting has stopped the list.
const STILL: i64 = 60 * MS;
/// How much of the end of the gesture counts.
const WINDOW: i64 = 100 * MS;
/// Flicks further apart than this start again from the beginning.
const PAUSE: i64 = 1200 * MS;
/// The even run: this many samples, this far apart, after a gap that makes the toolkit forget the rest.
const RUN: (i64, i64, i64) = (12, 4 * MS, 60 * MS);

#[derive(Default)]
pub struct Flywheel {
    streak: usize,
    before: Option<(i64, (i8, i8))>,
    start: i64,
    from: (f32, f32),
    path: Vec<(i64, (f32, f32))>,
}

fn away(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl Flywheel {
    /// Times are nanoseconds, positions are density-independent pixels.
    pub fn down(&mut self, t: i64, at: (f32, f32)) {
        if self.before.is_none_or(|b| t - b.0 > PAUSE) {
            self.streak = 0;
        }
        (self.start, self.from) = (t, at);
        self.path.clear();
        self.path.push((t, at));
    }
    pub fn moved(&mut self, t: i64, at: (f32, f32)) {
        if self.path.last().is_some_and(|l| t >= l.0) {
            self.path.retain(|p| t - p.0 < 4 * WINDOW);
            self.path.push((t, at));
        }
    }
    /// A second finger or a cancelled touch isn't a flick.
    pub fn stop(&mut self) {
        self.streak = 0;
        self.before = None;
        self.path.clear();
    }
    /// The finger has lifted. If that was a flick, returns its speed in pixels a second.
    pub fn up(&mut self, t: i64, at: (f32, f32)) -> Option<(f32, f32)> {
        if self.path.last().is_some_and(|l| away(l.1, at) > 0.5) {
            self.moved(t, at);
        }
        let v = self.speed(t, at);
        self.path.clear();
        let Some(v) = v else {
            self.streak = 0;
            self.before = None;
            return None;
        };
        let way = if v.0.abs() > v.1.abs() { (v.0.signum() as i8, 0) } else { (0, v.1.signum() as i8) };
        if self.before.is_some_and(|b| b.1 != way) {
            self.streak = 0;
        }
        let quick = t - self.start < QUICK && away(self.from, at) > 30. && v.0.hypot(v.1) > 400.;
        let gain = if quick { GAIN[self.streak.min(GAIN.len() - 1)] } else { 1. };
        (self.streak, self.before) = if quick { (self.streak + 1, Some((t, way))) } else { (0, None) };
        Some((v.0 * gain, v.1 * gain))
    }
    fn speed(&self, t: i64, at: (f32, f32)) -> Option<(f32, f32)> {
        if away(self.from, at) < 14. {
            return None;
        }
        // When did the finger last really move?
        let moving = self.path.iter().rposition(|p| away(p.1, at) > 2.)?;
        let end = self.path.get(moving + 1).map_or(t, |p| p.0);
        if t - end > STILL {
            return None;
        }
        let mean = |s: &(i64, (f32, f32))| {
            let dt = (end - s.0).max(8 * MS) as f32 / 1e9;
            ((at.0 - s.1.0) / dt, (at.1 - s.1.1) / dt)
        };
        let size = |v: (f32, f32)| v.0.hypot(v.1);
        // The best average over the last part of the gesture, so a slowing lift doesn't spoil it…
        let mut best = (0., 0.);
        let mut last = None;
        for s in self.path[..=moving].iter().rev().take_while(|s| end - s.0 <= WINDOW) {
            let v = mean(s);
            if last.is_none() && end - s.0 >= 24 * MS {
                last = Some(size(v));
            }
            if end - s.0 >= 16 * MS && size(v) > size(best) {
                best = v;
            }
        }
        if size(best) == 0. {
            best = mean(&self.path[moving]);
        }
        // …unless it had all but stopped, which is someone placing the list.
        (size(best) >= 50. && last.unwrap_or(f32::MAX) > size(best) * 0.15).then_some(best)
    }
    /// The even run of samples that tells the toolkit about `speed`. The last one is at `at`.
    pub fn run(t: i64, at: (f32, f32), speed: (f32, f32)) -> Vec<(i64, (f32, f32))> {
        let (n, step, gap) = RUN;
        (0..n)
            .map(|i| {
                let left = ((n - 1 - i) * step) as f32 / 1e9;
                (t + gap + i * step, (at.0 - speed.0 * left, at.1 - speed.1 * left))
            })
            .collect()
    }
}
