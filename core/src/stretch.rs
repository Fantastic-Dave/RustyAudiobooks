//! Changes speed without changing pitch, by overlapping similar-sounding slices (WSOLA).
pub struct Stretch { ch: usize, seq: usize, ov: usize, seek: usize, speed: f64, buf: Vec<f32>, tail: Vec<f32>, frac: f64 }
impl Stretch {
    pub fn new(rate: u32, ch: usize, speed: f64) -> Self {
        let f = |ms: f64| (rate as f64 * ms / 1000.) as usize;
        Self { ch, seq: f(42.), ov: f(9.), seek: f(14.), speed, buf: vec![], tail: vec![], frac: 0. }
    }
    pub fn set_speed(&mut self, s: f64) { self.speed = s }
    /// Input frames held back, waiting for enough context.
    pub fn held(&self) -> usize { self.buf.len() / self.ch }
    pub fn clear(&mut self) { self.buf.clear(); self.tail.clear(); self.frac = 0. }
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let c = self.ch;
        if (self.speed - 1.).abs() < 0.001 {
            if !self.buf.is_empty() || !self.tail.is_empty() {
                // Join the held-back audio on without a click.
                let n = (self.tail.len()).min(self.buf.len());
                for i in 0..n { let k = (i / c) as f32 / self.ov as f32; self.buf[i] = self.tail[i] * (1. - k) + self.buf[i] * k }
                out.append(&mut self.buf);
                self.tail.clear();
                self.frac = 0.;
            }
            out.extend_from_slice(input);
            return;
        }
        self.buf.extend_from_slice(input);
        let step = self.seq - self.ov;
        let mut at = 0usize;
        loop {
            let skip = self.speed * step as f64 + self.frac;
            let need = (skip.ceil() as usize + self.ov).max(self.seq) + self.seek;
            if self.buf.len() / c < at + need { break }
            let b = &self.buf[at * c..];
            let off = if self.tail.is_empty() { 0 } else { self.best(b) };
            if self.tail.is_empty() { out.extend_from_slice(&b[..self.ov * c]) } else {
                for i in 0..self.ov { let k = i as f32 / self.ov as f32; for j in 0..c { out.push(self.tail[i * c + j] * (1. - k) + b[(off + i) * c + j] * k) } }
            }
            out.extend_from_slice(&b[(off + self.ov) * c..(off + step) * c]);
            self.tail.clear();
            self.tail.extend_from_slice(&b[(off + step) * c..(off + self.seq) * c]);
            at += skip as usize;
            self.frac = skip.fract();
        }
        self.buf.drain(..(at * c).min(self.buf.len()));
    }
    fn best(&self, b: &[f32]) -> usize {
        let c = self.ch;
        const D: usize = 4;
        let score = |off: usize, d: usize| { let (mut x, mut e) = (0f32, 1e-6f32); let mut i = 0; while i < self.ov { let (p, q) = (self.tail[i * c], b[(off + i) * c]); x += p * q; e += q * q; i += d } x / e.sqrt() };
        let (mut bo, mut bs) = (0, f32::MIN);
        let mut o = 0;
        while o < self.seek { let s = score(o, D); if s > bs { bs = s; bo = o } o += D }
        let (lo, hi) = (bo.saturating_sub(D - 1), (bo + D).min(self.seek));
        bs = f32::MIN;
        for o in lo..hi { let s = score(o, 2); if s > bs { bs = s; bo = o } }
        bo
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn crossings(v: &[f32]) -> usize { v.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count() }
    #[test]
    fn keeps_pitch_and_changes_length() {
        for speed in [0.75, 1.25, 1.5, 2., 3.] {
            let inp: Vec<f32> = (0..44100 * 4).map(|i| (i as f32 * 220. * 2. * std::f32::consts::PI / 44100.).sin() * 0.5).collect();
            let (mut s, mut out) = (Stretch::new(44100, 1, speed), vec![]);
            for c in inp.chunks(1024) { s.process(c, &mut out) }
            let secs = out.len() as f64 / 44100.;
            assert!((secs - 4. / speed).abs() < 0.12, "{speed}: {secs}");
            let hz = crossings(&out) as f64 / secs;
            assert!((hz - 220.).abs() < 4., "{speed}: {hz} Hz");
            let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
            assert!(jump < 0.06, "click at {speed}: {jump}");
        }
    }
}
