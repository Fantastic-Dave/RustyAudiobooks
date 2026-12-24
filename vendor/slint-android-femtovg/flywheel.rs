//! Lets quick, repeated flicks build up speed, so a long list can be crossed in a few of them.
//!
//! The toolkit works out a flick's speed from the times of its touch samples, and treats every
//! flick as if the list were standing still. Shortening the time between samples makes it see a
//! faster finger, without moving the content anywhere the finger didn't.

/// How much faster each flick in a row counts as.
const GAIN: [f32; 6] = [1.25, 1.9, 2.9, 4.2, 5.6, 7.];
const MS: i64 = 1_000_000;
/// A slower gesture than this is a drag: the person is placing the list, not throwing it.
const QUICK: i64 = 350 * MS;
/// A finger still for this long before lifting has stopped the list.
const STILL: i64 = 40 * MS;
/// Flicks further apart than this start again from the beginning.
const PAUSE: i64 = 1200 * MS;

#[derive(Default)]
pub struct Flywheel {
    streak: usize,
    before: Option<(i64, (i8, i8))>,
    start: i64,
    last: i64,
    /// Time handed out so far in this gesture, on the shortened clock.
    shown: i64,
    from: (f32, f32),
    at: (f32, f32),
}

impl Flywheel {
    /// Times are nanoseconds, positions are density-independent pixels. Each returns the time to pass on.
    pub fn down(&mut self, t: i64, at: (f32, f32)) -> i64 {
        if self.before.is_none_or(|b| t - b.0 > PAUSE) {
            self.streak = 0;
        }
        (self.start, self.last, self.shown, self.from, self.at) = (t, t, t, at, at);
        t
    }
    pub fn moved(&mut self, t: i64, at: (f32, f32)) -> i64 {
        self.at = at;
        self.pass(t)
    }
    pub fn up(&mut self, t: i64, at: (f32, f32)) -> i64 {
        self.at = at;
        let still = t - self.last > STILL;
        let shown = self.pass(t);
        let (x, y) = (at.0 - self.from.0, at.1 - self.from.1);
        let (far, long) = (x.abs().max(y.abs()), t - self.start);
        // At least 500 pixels a second, over more than a twitch.
        if !still && long < QUICK && far > 30. && far * 1e9 / long.max(1) as f32 > 500. {
            let way = self.way().unwrap_or_default();
            self.streak = if self.before.is_some_and(|b| b.1 == way) { self.streak + 1 } else { 1 };
            self.before = Some((t, way));
        } else {
            self.stop();
        }
        shown
    }
    /// A second finger or a cancelled touch isn't a flick.
    pub fn stop(&mut self) {
        self.streak = 0;
        self.before = None;
    }
    fn way(&self) -> Option<(i8, i8)> {
        let (x, y) = (self.at.0 - self.from.0, self.at.1 - self.from.1);
        if x.abs().max(y.abs()) < 8. {
            None
        } else if x.abs() > y.abs() {
            Some((x.signum() as i8, 0))
        } else {
            Some((0, y.signum() as i8))
        }
    }
    fn pass(&mut self, t: i64) -> i64 {
        let step = (t - self.last).max(0);
        self.last = self.last.max(t);
        let turned = self.way().is_some_and(|w| self.before.is_some_and(|b| b.1 != w));
        let gain = if step > STILL || t - self.start > QUICK {
            1.
        } else {
            GAIN[if turned { 0 } else { self.streak.min(GAIN.len() - 1) }]
        };
        self.shown += (step as f64 / gain as f64) as i64;
        self.shown
    }
}
