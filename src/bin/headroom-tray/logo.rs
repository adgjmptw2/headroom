//! The tools' logos (lobe-icons, MIT; see `assets/logos/README.md`): drawn into 96×96 premultiplied RGBA by
//! `build.rs`, shrunk here by area averaging to the size asked for, and kept per size.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use headroom::model::Vendor;

const MASTER: usize = 96;
static LOGOS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logos.bin"));
/// Sizes kept at once; a scale change starts over.
const CACHE_MAX: usize = 32;

/// Premultiplied RGBA, 0–1, row by row.
pub type Bitmap = Rc<Vec<[f32; 4]>>;

/// Where the vendor's logo is in `logos.bin`, and whether it is one flat colour (drawn in the text colour).
fn slot(v: Vendor) -> (usize, bool) {
    match v {
        Vendor::Claude => (0, false),
        Vendor::Codex => (1, true),
        Vendor::Agy => (2, false),
        Vendor::OpenCode => (3, true),
    }
}

/// A logo that has no colours of its own and takes the text colour.
pub fn is_mono(v: Vendor) -> bool {
    slot(v).1
}

thread_local! {
    static CACHE: RefCell<HashMap<(usize, usize), Bitmap>> = RefCell::new(HashMap::new());
}

/// `v`'s logo, `n`×`n`.
pub fn bitmap(v: Vendor, n: usize) -> Bitmap {
    let n = n.clamp(1, 4 * MASTER);
    let (i, _) = slot(v);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(b) = c.get(&(i, n)) {
            return b.clone();
        }
        if c.len() >= CACHE_MAX {
            c.clear();
        }
        let len = MASTER * MASTER * 4;
        let b = Rc::new(shrink(&LOGOS[i * len..(i + 1) * len], n));
        c.insert((i, n), b.clone());
        b
    })
}

/// Each target pixel is the area-weighted average of the master pixels it covers.
fn shrink(src: &[u8], n: usize) -> Vec<[f32; 4]> {
    let k = MASTER as f64 / n as f64;
    let mut out = vec![[0.0f32; 4]; n * n];
    for ty in 0..n {
        let (y0, y1) = (ty as f64 * k, (ty + 1) as f64 * k);
        for tx in 0..n {
            let (x0, x1) = (tx as f64 * k, (tx + 1) as f64 * k);
            let mut acc = [0.0f64; 4];
            for sy in (y0.floor() as usize)..(y1.ceil() as usize).min(MASTER) {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                for sx in (x0.floor() as usize)..(x1.ceil() as usize).min(MASTER) {
                    let w = wy * (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    let p = &src[(sy * MASTER + sx) * 4..][..4];
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += f64::from(*v) * w;
                    }
                }
            }
            let area = k * k * 255.0;
            out[ty * n + tx] = acc.map(|a| (a / area).min(1.0) as f32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_logo_is_there_at_small_and_large_sizes() {
        assert_eq!(LOGOS.len(), 4 * MASTER * MASTER * 4);
        for v in [Vendor::Claude, Vendor::Codex, Vendor::Agy, Vendor::OpenCode] {
            for n in [10, 14, 18, 20, 40] {
                let b = bitmap(v, n);
                assert_eq!(b.len(), n * n);
                let ink: f32 = b.iter().map(|p| p[3]).sum();
                let share = ink / (n * n) as f32;
                assert!((0.12..0.9).contains(&share), "{v:?} {n}: covers {share}");
                assert!(b.iter().all(|p| p[0] <= p[3] + 1e-4), "{v:?}: premultiplied");
            }
        }
        // Claude's logo is orange, OpenAI's has no colour of its own
        let c = bitmap(Vendor::Claude, 20);
        let (r, b): (f32, f32) = c.iter().fold((0.0, 0.0), |(r, b), p| (r + p[0], b + p[2]));
        assert!(r > 2.0 * b, "{r} {b}");
        assert!(is_mono(Vendor::Codex) && !is_mono(Vendor::Agy));
    }
}
