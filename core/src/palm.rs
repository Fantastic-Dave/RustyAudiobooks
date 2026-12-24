//! Reads the text and pictures out of MOBI and AZW3 files.
pub struct Palm { pub title: String, pub text: String, pub images: Vec<Vec<u8>>, /** Kindle Format 8: many small pages rather than one long one */ pub kf8: bool }
fn u16b(b: &[u8], o: usize) -> Option<usize> { Some(u16::from_be_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize) }
fn u32b(b: &[u8], o: usize) -> Option<usize> { Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize) }

pub fn read(f: &[u8]) -> Result<Palm, String> { parse(f).ok_or("This isn't a valid Kindle ebook.".to_string())? }
fn parse(f: &[u8]) -> Option<Result<Palm, String>> {
    if f.get(60..68)? != b"BOOKMOBI" { return None }
    let n = u16b(f, 76)?; let at: Vec<usize> = (0..n).map(|i| u32b(f, 78 + 8 * i)).collect::<Option<_>>()?;
    let rec = |i: usize| -> &[u8] { at.get(i).and_then(|a| f.get(*a..*at.get(i + 1).unwrap_or(&f.len()))).unwrap_or(&[]) };
    let h = rec(0); let (kind, count) = (u16b(h, 0)?, u16b(h, 8)?);
    if u16b(h, 12)? != 0 { return Some(Err("This ebook is copy-protected, so it can't be opened here.".into())) }
    let (len, utf8, version) = (u32b(h, 20)?, u32b(h, 28)? == 65001, u32b(h, 36)?);
    let flags = if len >= 0xe4 && version >= 5 { u16b(h, 0xf2).unwrap_or(0) } else { 0 };
    let mut huff = if kind == 17480 { let (a, c) = (u32b(h, 0x70)?, u32b(h, 0x74)?); Some(Huff::new(rec(a), &(1..c).map(|i| rec(a + i)).collect::<Vec<_>>())?) } else { None };
    let mut out = Vec::with_capacity(u32b(h, 4)?.min(64 << 20));
    for i in 1..=count { let r = rec(i); let r = &r[..r.len().saturating_sub(tail(r, flags))]; match kind { 1 => out.extend_from_slice(r), 2 => lz(r, &mut out), 17480 => huff.as_mut()?.unpack(r, &mut out, 0)?, _ => return None } }
    let kf8 = version == 8;
    // Style sheets and drawings follow the text in newer files; this record says where they start.
    if kf8 && let Some(x) = u32b(h, 0xc0) { let r = rec(x); if r.starts_with(b"FDST") && let Some(e) = u32b(r, 4).and_then(|o| u32b(r, o + 4)) && e > 0 { out.truncate(e) } }
    let show = |b: &[u8]| if utf8 { String::from_utf8_lossy(b).into_owned() } else { b.iter().map(|c| latin(*c)).collect() };
    let first = u32b(h, 0x6c).unwrap_or(n); let images = (first.min(n)..n).map(|i| rec(i).to_vec()).collect();
    let title = u32b(h, 0x54).zip(u32b(h, 0x58)).and_then(|(o, l)| h.get(o..o + l)).map(show).unwrap_or_default();
    Some(Ok(Palm { title, text: show(&out), images, kf8 }))
}
fn latin(c: u8) -> char { const W: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ']; if (0x80..0xa0).contains(&c) { W[c as usize - 0x80] } else { c as char } }
/// Bytes at the end of a record that aren't text.
fn tail(r: &[u8], flags: usize) -> usize {
    let mut n = 0; let mut f = flags >> 1;
    while f > 0 { if f & 1 == 1 { let (mut v, mut bit, mut i) = (0usize, 0, r.len() - n.min(r.len())); while i > 0 { i -= 1; v |= (r[i] as usize & 0x7f) << bit; bit += 7; if r[i] & 0x80 != 0 || bit >= 28 { break } } n += v } f >>= 1 }
    if flags & 1 == 1 && r.len() > n { n += (r[r.len() - n - 1] as usize & 3) + 1 }
    n
}
fn lz(r: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < r.len() {
        let c = r[i]; i += 1;
        match c { 1..=8 => { let e = (i + c as usize).min(r.len()); out.extend_from_slice(&r[i..e]); i = e } 0..=0x7f => out.push(c), 0xc0.. => { out.push(b' '); out.push(c ^ 0x80) }
            _ => { let Some(d) = r.get(i) else { break }; i += 1; let v = (c as usize) << 8 | *d as usize; let (back, n) = ((v >> 3) & 0x7ff, (v & 7) + 3); if back == 0 || back > out.len() { continue } for _ in 0..n { out.push(out[out.len() - back]) } } }
    }
}
struct Huff { quick: Vec<(u32, bool, u32)>, min: [u32; 33], max: [u32; 33], words: Vec<(Vec<u8>, bool)> }
impl Huff {
    fn new(h: &[u8], dicts: &[&[u8]]) -> Option<Self> {
        if !h.starts_with(b"HUFF") { return None }
        let (a, b) = (u32b(h, 8)?, u32b(h, 12)?); let top = |v: u32, n: u32| if n == 0 { 0 } else { (((v as u64 + 1) << (32 - n)) - 1) as u32 };
        let quick = (0..256).map(|i| { let v = u32b(h, a + 4 * i)? as u32; let n = v & 0x1f; Some((n, v & 0x80 != 0, top(v >> 8, n))) }).collect::<Option<_>>()?;
        let (mut min, mut max) = ([0; 33], [0; 33]);
        for n in 1..33 { min[n] = ((u32b(h, b + 8 * (n - 1))? as u64) << (32 - n)) as u32; max[n] = top(u32b(h, b + 8 * (n - 1) + 4)? as u32, n as u32) }
        let mut words = vec![];
        for d in dicts { if !d.starts_with(b"CDIC") { return None } let (all, bits) = (u32b(d, 8)?, u32b(d, 12)?); for i in 0..(1usize << bits.min(20)).min(all.saturating_sub(words.len())) { let o = 16 + u16b(d, 16 + 2 * i)?; let n = u16b(d, o)?; words.push((d.get(o + 2..o + 2 + (n & 0x7fff))?.to_vec(), n & 0x8000 != 0)) } }
        Some(Self { quick, min, max, words })
    }
    fn unpack(&mut self, r: &[u8], out: &mut Vec<u8>, deep: u8) -> Option<()> {
        if deep > 32 { return None }
        let (mut at, end) = (0usize, r.len() * 8);
        while at < end {
            let mut code = 0u64; for k in 0..5 { code = code << 8 | *r.get(at / 8 + k).unwrap_or(&0) as u64 } let code = (code >> (8 - at % 8)) as u32;
            let (mut n, done, mut max) = self.quick[(code >> 24) as usize];
            if !done { while n < 32 && code < self.min[n as usize] { n += 1 } max = self.max[n as usize] }
            if n == 0 { return None }
            at += n as usize; if at > end { break }
            let i = ((max.wrapping_sub(code)) >> (32 - n)) as usize;
            if !self.words.get(i)?.1 { let w = std::mem::take(&mut self.words[i].0); let mut o = vec![]; self.unpack(&w, &mut o, deep + 1)?; self.words[i] = (o, true) }
            out.extend_from_slice(&self.words[i].0);
        }
        Some(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compression() {
        let mut o = vec![]; lz(b"abc \x80\x21\xe1", &mut o); assert_eq!(o, b"abc abc  a");
        // every byte is an 8-bit code; word 255-b
        let mut h = b"HUFF\0\0\0\x18".to_vec(); h.extend([0, 0, 0, 24, 0, 0, 4, 24, 0, 0, 0, 0, 0, 0, 0, 0]); for _ in 0..256 { h.extend(((255u32 << 8) | 0x88).to_be_bytes()) } h.extend([0; 256]);
        let mut d = b"CDIC\0\0\0\x10".to_vec(); d.extend(3u32.to_be_bytes()); d.extend(8u32.to_be_bytes()); let ws: [(&[u8], u16); 3] = [(b"he", 0x8000), (b"llo", 0x8000), (&[255, 254], 0)]; let mut off = 6u16; let mut body = vec![]; for (w, f) in ws { d.extend(off.to_be_bytes()); body.extend((w.len() as u16 | f).to_be_bytes()); body.extend(w); off += 2 + w.len() as u16 } d.extend(body);
        let mut x = Huff::new(&h, &[&d]).unwrap(); let mut o = vec![]; x.unpack(&[253, 255, 254], &mut o, 0).unwrap(); assert_eq!(o, b"hellohello");
        assert_eq!(tail(b"text\x01", 1), 2); assert_eq!(tail(b"textab\x83", 2), 3);
    }
}
