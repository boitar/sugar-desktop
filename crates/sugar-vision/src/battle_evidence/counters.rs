use super::{Pixels, rgb};

/// The HUD uses square numerals. Sample the centres of their seven strokes
/// rather than decoding all the small, glowing text every few milliseconds.
/// The digits 1, 4 and 7 have a narrow stem or a diagonal instead.
pub(super) fn numeral(ink: impl Fn(i32, i32) -> bool) -> Option<u8> {
    let strokes = [
        ink(0, -8),
        ink(-8, -3),
        ink(8, -3),
        ink(0, 0),
        ink(-8, 3),
        ink(8, 3),
        ink(0, 8),
    ];
    let mask = strokes
        .into_iter()
        .fold(0_u8, |acc, bit| (acc << 1) | u8::from(bit));
    let hollow = !ink(0, -4) && !ink(0, 4);
    match mask {
        0b1110111 if hollow => Some(0),
        0b1011101 if hollow => Some(2),
        0b1011011 if hollow => Some(3),
        0b1101011 if hollow => Some(5),
        0b1101111 if hollow => Some(6),
        0b1111111 if hollow => Some(8),
        0b1111011 if hollow => Some(9),
        _ if ink(0, -4)
            && ink(0, 0)
            && ink(0, 5)
            && ink(0, 8)
            && !ink(-7, 0)
            && !ink(7, 0)
            && !ink(7, -6)
            && !ink(-7, 6) =>
        {
            Some(1)
        }
        _ if ink(4, -6) && ink(4, 8) && ink(-6, 4) && ink(0, 4) && !ink(-6, -6) && !ink(-4, 8) => {
            Some(4)
        }
        _ if ink(0, -8)
            && ink(4, -5)
            && ink(0, 0)
            && (ink(-4, 6) || ink(-3, 6))
            && !ink(-7, -4)
            && !ink(7, 5)
            && !ink(3, 8) =>
        {
            Some(7)
        }
        _ => None,
    }
}

/// White digits inside the red intent diamond, never the HP or shield
/// numbers to its right. Infinity is shorter and must not become an eight.
pub(super) fn countdown(pixels: Pixels<'_>, x: i32, y: i32) -> Option<u8> {
    let white = |i, j| rgb(pixels, x + i, y + j).into_iter().min().unwrap_or(0);
    // A neighbouring hit effect can bleed into the margin of a two-digit
    // diamond. Isolate the bright strokes, but never accept a lone digit from
    // this pass: losing the leading 1 would dangerously change target order.
    let bloom = (-12..=13).any(|j| white(-16, j) >= 167 || white(16, j) >= 167);
    let threshold = if bloom { 200 } else { 167 };
    let ink = |i, j| (!bloom || (-10..=10).contains(&j)) && white(i, j) >= threshold;
    let mut columns = [false; 33];
    let (mut top, mut bottom) = (20, -20);
    for (col, flag) in columns.iter_mut().enumerate() {
        for j in -12..=13 {
            if ink(col as i32 - 16, j) {
                *flag = true;
                top = top.min(j);
                bottom = bottom.max(j);
            }
        }
    }
    if !(13..=18).contains(&(bottom - top)) || columns[0] || columns[32] {
        return None;
    }
    let mut value = 0;
    let mut digits = 0;
    for (i, &lit) in columns.iter().enumerate() {
        if !lit || columns[i - 1] {
            continue;
        }
        let w = columns[i..].iter().take_while(|&&b| b).count() as i32;
        let min = i as i32 - 16;
        let bit = |u: i32, v: i32| {
            ink(
                min + ((u + 10) * (w - 1) + 10) / 20,
                top + ((v + 10) * (bottom - top) + 10) / 20,
            )
        };
        // The 1 and 2 in a two-digit diamond may have two-row top strokes.
        let bit = |u, v| bit(u, v) || (v == -8 && bit(u, -9));
        let d = if (4..=8).contains(&w) && bit(8, 0) && bit(8, 7) && bit(-4, -8) && !bit(-6, 4) {
            1
        } else if (9..=15).contains(&w) {
            // Some small 5s have a raised crossbar. Only accept the full 5
            // pattern at this offset, leaving other digits and HUD probes alone.
            numeral(bit).or_else(|| {
                numeral(|u, v| match (u, v) {
                    (0, 0) => bit(0, -2),
                    (_, -3) => bit(u, -4),
                    _ => bit(u, v),
                })
                .filter(|&n| n == 5)
            })?
        } else {
            return None;
        };
        digits += 1;
        if digits > 2 || (digits == 2 && value == 0) {
            return None;
        }
        value = value * 10 + d;
    }
    (digits != 0 && (!bloom || digits == 2)).then_some(value)
}

pub(super) fn hand_count(pixels: Pixels<'_>) -> Option<u8> {
    let ink = |x, y| {
        let [r, g, b] = rgb(pixels, x, y);
        r >= 163 && g >= 163 && b >= 163
    };
    // The numerator turns red at 10/10. Its narrow leading 1 also moves the slash.
    if [
        (631, 695),
        (631, 706),
        (643, 694),
        (638, 698),
        (648, 704),
        (643, 707),
    ]
    .into_iter()
    .all(|(x, y)| {
        let [r, g, b] = rgb(pixels, x, y);
        r >= 210 && g < 121 && b < 165
    }) && ink(658, 694)
        && ink(654, 705)
    {
        return Some(10);
    }
    // `01/10` is also narrower than `02/10..09/10`, shifting the centred text
    // inward (+3..4 px on the leading 0, -4 px on the slash).
    if [
        (634, 694),
        (630, 698),
        (640, 698),
        (630, 704),
        (640, 704),
        (634, 707),
        (645, 694),
        (648, 694),
        (648, 700),
        (648, 707),
        (658, 694),
        (654, 707),
    ]
    .into_iter()
    .all(|(x, y)| ink(x, y))
        && !ink(635, 700)
        && !ink(645, 700)
        && !ink(645, 706)
        && !ink(651, 700)
        && !ink(653, 694)
    {
        return Some(1);
    }
    if ![
        (630, 694),
        (626, 697),
        (636, 698),
        (626, 704),
        (636, 703),
        (630, 707),
        (662, 694),
        (658, 706),
    ]
    .into_iter()
    .all(|(x, y)| ink(x, y))
        || ink(630, 700)
        || ink(657, 694)
    {
        return None;
    }
    let read = |x_for: fn(i32) -> i32, y_for: fn(i32) -> i32| {
        numeral(|u, v| {
            let y = y_for(v);
            ink(x_for(u), y) || (u == 8 && ink(652, y))
        })
    };
    // Native 720p CN HUD places the bottom stroke at y=706; 1080p->720p and
    // Global zh-TW place it at y=707 with the open upper-right gap of 6 at y=698
    // and the upper diagonal of 7 at (650, 696).
    read(
        |u| 647 + (u * 6).div_euclid(10),
        |v| 700 + (v * 8).div_euclid(10),
    )
    .or_else(|| {
        read(
            |u| (64750 + u * 65).div_euclid(100),
            |v| (70100 + v * 85).div_euclid(100),
        )
    })
}

pub(super) fn actions(pixels: Pixels<'_>) -> Option<u8> {
    let min_rgb = |x: i32, y: i32| {
        let [r, g, b] = rgb(pixels, x, y);
        r.min(g).min(b)
    };
    let ink = |u: i32, v: i32, threshold: i32| {
        let x = 640 + (u * 13) / 10;
        let y = 670 + (v * 17) / 10;
        // On 1080p->720p / Global zh-TW, the upper serif of `3`/`2`/`5`/`6`
        // extends to y=665 while true upper vertical strokes continue through
        // y=666 into the middle bar.
        min_rgb(x, y) >= threshold && (v != -3 || min_rgb(x, y + 1) >= threshold)
    };
    let zero_ink = |u: i32, v: i32| {
        let x = 640 + (u * 13) / 10;
        let y = 670 + (v * 17) / 10;
        let gray = |px, py| {
            let [r, g, b] = rgb(pixels, px, py);
            let lo = r.min(g).min(b);
            let hi = r.max(g).max(b);
            lo >= 165 && hi <= 210 && hi - lo <= 16
        };
        gray(x, y) && (v != -3 || gray(x, y + 1))
    };
    let flat_zero_ink = |u: i32, v: i32| {
        let x = 640 + (u * 13) / 10;
        let y = 670 + (v * 17) / 10;
        let flat = |px, py| {
            let [r, g, b] = rgb(pixels, px, py);
            let lo = r.min(g).min(b);
            let hi = r.max(g).max(b);
            lo >= 164 && hi <= 178 && hi - lo <= 8
        };
        flat(x, y) && (v != -3 || flat(x, y + 1))
    };
    // Zero AP is neutral gray (around 170), other numbers are bright white over
    // a blue glow. Requiring low chroma stops warm card art behind a 3-card
    // hand from filling the hollow center of 0, and `flat_zero_ink` also
    // isolates exact RGB(170,170,170) strokes from brighter neutral card art
    // (e.g. RGB(184,183,189)) visible through the hollow center.
    let value = numeral(|u, v| ink(u, v, 244)).or_else(|| {
        // Bright card-art glints at x=649 (`u=+7`) can collide with `numeral`'s
        // wide `!ink(7, -6)` guard for `1` while the immediate margins right beside
        // the vertical stem (`x=645` and `x=635, y=683`) remain dark/blue.
        let one_stem = [
            (0, -8),
            (-4, -8),
            (0, -4),
            (0, 0),
            (0, 5),
            (0, 8),
        ]
        .into_iter()
        .all(|(u, v)| ink(u, v, 244));
        let margins_clear = [
            (645, 657),
            (645, 664),
            (645, 670),
            (645, 678),
            (645, 683),
            (631, 670),
            (631, 680),
            (635, 683),
        ]
        .into_iter()
        .all(|(x, y)| min_rgb(x, y) < 244);
        (one_stem && margins_clear).then_some(1)
    });
    value.or_else(|| {
        (numeral(|u, v| ink(u, v, 165)) == Some(0)
            || numeral(zero_ink) == Some(0)
            || numeral(flat_zero_ink) == Some(0))
        .then_some(0)
    })
}
