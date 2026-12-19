//! Enemy values are indexed by the same HP/intent anchor as the target.
//! Never derive current HP from a nominal enemy maximum, or a missing
//! caption from the remaining stripe. Shielded and occluded tracks can disagree.
use super::{Pixels, rgb};
use sugar_core::combat::EnemyVitals;

pub(super) fn read(pixels: Pixels<'_>, x: i32, y: i32, pink: bool) -> EnemyVitals {
    let get = |u, v| rgb(pixels, x + u, y + v);
    // The tiny absolute captions have similar glyphs (3/8, 6/9). Never
    // expose a guessed integer as a verified HP or shield value.
    EnemyVitals {
        hp_percent: pink.then(|| track(&get, false, 1280 - x)).flatten(),
        tenacity_percent: track(&get, true, 1280 - x),
        status_icons: status_row(&get, 1280 - x),
        ..Default::default()
    }
}

type Sample<'a> = dyn Fn(i32, i32) -> [i32; 3] + 'a;

// The two strips have independently sloped edges. Require two rows to agree
// on both the right edge and the fill boundary, including a visible end cap.
fn track(get: &Sample<'_>, lower: bool, available: i32) -> Option<u8> {
    let filled = |[r, g, b]: [i32; 3]| {
        if lower {
            r >= 149 && g >= 182 && b >= 174 && r.max(g).max(b) >= 232
        } else {
            r > 223 && (35..=107).contains(&g) && (113..=190).contains(&b)
        }
    };
    let empty = |[r, g, b]: [i32; 3]| {
        let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
        lo >= 45 && hi <= 78 && hi - lo <= 13
    };
    let scan = |dy| {
        let start = (0..=17).find(|&u| filled(get(u, dy)) && filled(get(u + 1, dy)))?;
        let mut last_fill = 0;
        let mut last_empty = 0;
        let mut gap = 0;
        for d in 0..=234 {
            let p = get(start + d, dy);
            if filled(p) {
                if last_empty != 0 {
                    return None;
                }
                last_fill = d + 1;
                gap = 0;
            } else if empty(p) {
                last_empty = d + 1;
                gap = 0;
            } else {
                gap += 1;
                if gap > 3 {
                    break;
                }
            }
        }
        let len = last_empty.max(last_fill);
        if !(119..=146).contains(&len) && !(196..=225).contains(&len) {
            return None;
        }
        if start + len + 2 >= available
            || last_fill < 8
            || (last_empty != 0 && last_empty - last_fill < 4)
        {
            return None;
        }
        let dark = (0..=2).any(|d| get(start + len + d, dy).into_iter().all(|c| c < 42));
        if !dark || (lower && start < 4) || (!lower && start > 7) {
            return None;
        }
        Some((len, last_fill))
    };
    let dy = if lower { 11 } else { 3 };
    let (w, f) = scan(dy)?;
    let (w2, f2) = scan(dy + 1)?;
    if (w - w2).abs() > 2 || (f - f2).abs() > 2 {
        return None;
    }
    Some(((f * 100 + w / 2) / w) as u8)
}

// Buff/debuff symbols begin after the action-type badge. Read a contiguous
// row of tall glyphs; the small stack digits are part of the same slot.
fn status_row(get: &Sample<'_>, available: i32) -> Option<u8> {
    let mut count = 0;
    for i in 0..5 {
        let left = 19 + 31 * i;
        if left + 22 > available {
            break;
        }
        let mut rows = 0;
        let mut ink = 0;
        let mut dark = 0;
        let mut white = 0;
        for dy in 19..=42 {
            let n = (left..left + 22)
                .filter(|&dx| {
                    let [r, g, b] = get(dx, dy);
                    dark += usize::from(r < 63 && g < 63 && b < 68);
                    white += usize::from(r > 220 && g > 220 && b > 215);
                    r >= 164 && g >= 164 && b >= 153
                })
                .count();
            rows += u8::from(n >= 2);
            ink += n;
        }
        // A spell flare paints several neighbouring cells bright without
        // leaving the high-contrast foreground and dark backing of an icon.
        if rows < 11 || !(42..=240).contains(&ink) || dark < 80 || white < 22 {
            break;
        }
        count += 1;
    }
    (count != 0).then_some(count)
}
