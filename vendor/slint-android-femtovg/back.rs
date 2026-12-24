//! From Android 14 on, one press of Back can reach a native app twice: as a key, and through the
//! newer "back invoked" call. Acting on both goes back two steps, or closes the app.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    Key,
    Call,
}
/// The second report of a press follows the first well within this.
const PAIR: Duration = Duration::from_millis(700);

pub struct Presses(Option<(Way, Instant)>);
impl Presses {
    pub const fn new() -> Self {
        Self(None)
    }
    /// True when this is a new press, false when it's the other half of the last one.
    pub fn is_new(&mut self, way: Way, now: Instant) -> bool {
        if let Some((w, t)) = self.0
            && w != way
            && now.duration_since(t) < PAIR
        {
            // Used up: whatever comes next is a new press, however soon.
            self.0 = None;
            return false;
        }
        self.0 = Some((way, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Way::*, *};
    fn count(x: &[(Way, u64)]) -> usize {
        let (t, mut p) = (Instant::now(), Presses::new());
        x.iter()
            .filter(|(w, ms)| p.is_new(*w, t + Duration::from_millis(*ms)))
            .count()
    }
    #[test]
    fn one_press_counts_once() {
        assert_eq!(count(&[(Key, 0), (Call, 5)]), 1);
        assert_eq!(count(&[(Call, 0), (Key, 30)]), 1);
        assert_eq!(count(&[(Key, 0)]), 1);
        assert_eq!(count(&[(Call, 0)]), 1);
    }
    #[test]
    fn real_presses_all_count() {
        // Quick ones, by either route or both.
        assert_eq!(count(&[(Key, 0), (Key, 150), (Key, 300)]), 3);
        assert_eq!(count(&[(Call, 0), (Call, 150)]), 2);
        assert_eq!(count(&[(Key, 0), (Call, 5), (Key, 200), (Call, 205)]), 2);
        assert_eq!(count(&[(Key, 0), (Call, 5), (Call, 200), (Key, 205)]), 2);
        assert_eq!(count(&[(Key, 0), (Call, 2000)]), 2);
    }
}
