//! Where two pictures of the same thing differ (`imageDiff.ts`), as a
//! mark for each: a place is marked on the picture that has more going
//! on there (drawn lines, text, a watermark the other lacks), and on
//! both when neither does. Worked out on small copies of the same
//! shape, so it is quick and shows what is there, not every
//! compression speck.

/// The longer side of the small copies the pictures are compared as.
pub const LONG: f32 = 420.0;

/// The shape both pictures are made for comparing: the first one's,
/// with its longer side [`LONG`].
pub fn shape(width: u32, height: u32) -> [u32; 2] {
    let k = LONG / width.max(height).max(1) as f32;
    [((width as f32 * k).round() as u32).max(8), ((height as f32 * k).round() as u32).max(8)]
}

/// The sum of `v` over the square of side 2r+1 around each cell.
fn box_sum(v: &[f32], w: usize, h: usize, r: isize) -> Vec<f32> {
    let (mut across, mut out) = (vec![0.0; v.len()], vec![0.0; v.len()]);
    let (wi, hi) = (w as isize, h as isize);
    for y in 0..h {
        let mut run = 0.0;
        for x in -r..wi {
            if x + r < wi {
                run += v[y * w + (x + r) as usize];
            }
            if x - r > 0 {
                run -= v[y * w + (x - r - 1) as usize];
            }
            if x >= 0 {
                across[y * w + x as usize] = run;
            }
        }
    }
    for x in 0..w {
        let mut run = 0.0;
        for y in -r..hi {
            if y + r < hi {
                run += across[(y + r) as usize * w + x];
            }
            if y - r > 0 {
                run -= across[(y - r - 1) as usize * w + x];
            }
            if y >= 0 {
                out[y as usize * w + x] = run;
            }
        }
    }
    out
}

/// How busy the picture is at each cell: the change to the next cell
/// across and down.
fn detail(p: &[u8], w: usize, h: usize) -> Vec<f32> {
    let grey: Vec<f32> = p.as_chunks::<4>().0.iter().map(|c| 0.3 * f32::from(c[0]) + 0.59 * f32::from(c[1]) + 0.11 * f32::from(c[2])).collect();
    let mut out = vec![0.0; w * h];
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            out[y * w + x] = (grey[y * w + x] - grey[y * w + x + 1]).abs() + (grey[y * w + x] - grey[(y + 1) * w + x]).abs();
        }
    }
    out
}

/// The cells to mark on each of two pictures, given as RGBA of the same
/// `w` by `h`, and the share of the picture that differs.
pub fn differences(a: &[u8], b: &[u8], w: usize, h: usize) -> (Vec<bool>, Vec<bool>, f32) {
    let n = w * h;
    assert!(a.len() >= n * 4 && b.len() >= n * 4, "two pictures of the shape given");
    let apart: Vec<f32> = (0..n).map(|i| (0..3).map(|c| f32::from(a[i * 4 + c].abs_diff(b[i * 4 + c]))).fold(0.0, f32::max)).collect();
    // a place differs when its neighbourhood does: one speck is not a difference
    let near = box_sum(&apart, w, h, 1);
    let differs: Vec<f32> = near.iter().map(|v| if v / 9.0 >= 30.0 { 1.0 } else { 0.0 }).collect();
    let count = differs.iter().filter(|d| **d > 0.0).count();
    // grown a little, so a thin line is still seen
    let grown = box_sum(&differs, w, h, 2);
    let (da, db) = (box_sum(&detail(a, w, h), w, h, 4), box_sum(&detail(b, w, h), w, h, 4));
    let (mut ma, mut mb) = (vec![false; n], vec![false; n]);
    for i in (0..n).filter(|i| grown[*i] >= 2.0) {
        // marked where there is more to see; on both when it is much the same
        ma[i] = da[i] >= db[i] * 0.95;
        mb[i] = db[i] >= da[i] * 0.95;
    }
    (ma, mb, count as f32 / n as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, grey: u8) -> Vec<u8> {
        [grey, grey, grey, 255].repeat(w * h)
    }

    #[test]
    fn the_same_picture_has_no_differences_and_a_speck_is_not_one() {
        let (w, h) = (40, 30);
        let a = flat(w, h, 200);
        let (ma, mb, share) = differences(&a, &a, w, h);
        assert!(share == 0.0 && !ma.iter().any(|m| *m) && !mb.iter().any(|m| *m));
        // one cell a little off is lost in its neighbourhood
        let mut b = a.clone();
        b[(10 * w + 10) * 4] = 120;
        assert_eq!(differences(&a, &b, w, h).2, 0.0);
    }

    #[test]
    fn a_drawing_one_picture_lacks_is_marked_on_the_one_that_has_it() {
        let (w, h) = (60, 40);
        let a = flat(w, h, 220);
        // b has a checked patch where a is plain
        let mut b = a.clone();
        for y in 10..22 {
            for x in 20..34 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                b[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(v);
            }
        }
        let (ma, mb, share) = differences(&a, &b, w, h);
        assert!(share > 0.02 && share < 0.2);
        let at = 16 * w + 27;
        assert!(mb[at] && !ma[at], "marked on the picture with the drawing only");
        assert!(!ma[0] && !mb[0], "and nowhere near the corner");
        assert_eq!(shape(1600, 1200), [420, 315]);
        assert_eq!(shape(10, 4000), [8, 420]);
    }
}
