//! The left skill rail is stationary only between animations. Its EP label,
//! sloping rule, numeral and whole gauge segments must agree before a lit skill
//! can supply a point. This module neither selects a skill nor guesses targets.
use crate::{Pixels, Rect};
use sugar_core::{
    LogicalPoint,
    combat::{EgoEvidence, EgoSlot},
};

/// Read the three EGO buttons on an independently confirmed battle HUD.
/// Callers still check turn ownership, auto mode and consecutive stable frames.
pub fn read(pixels: Pixels<'_>) -> EgoEvidence {
    let Some(ep) = energy(pixels) else {
        return EgoEvidence::default();
    };
    EgoEvidence {
        ep: Some(ep),
        slots: [516, 581, 646].map(|y| slot(pixels, y, ep).unwrap_or_default()),
    }
}

// Seven stroke positions in the game's slanted font. A 2 passes through the
// middle on a diagonal, a 5 leaves the centre open. Only calibrated shapes
// return a value. The small chip's 4 has a thinner tip than the large digit.
fn digit(strokes: [bool; 7], large: bool) -> Option<u8> {
    let mask = strokes
        .into_iter()
        .fold(0_u8, |value, lit| value * 2 + u8::from(lit));
    match mask {
        0b1110111 if large => Some(0),
        0b1101001 if large => Some(1),
        0b1110001 => Some(2),
        0b1111011 => Some(3),
        0b1000110 if large => Some(4),
        0b0010110 | 0b1010110 if !large => Some(4),
        0b1100011 => Some(5),
        0b1101111 => Some(6),
        _ => None,
    }
}

fn energy(pixels: Pixels<'_>) -> Option<u8> {
    let lit = |(x, y)| {
        pixels
            .absolute(x, y)
            .is_some_and(|p| p.into_iter().min().unwrap() >= 172)
    };
    // EP letters and the diagonal separator below the counter. Do not accept
    // solid overlays or a toolbar still sliding in from the left.
    if ![
        (33, 501),
        (36, 500),
        (37, 504),
        (34, 509),
        (41, 501),
        (42, 505),
        (44, 504),
        (25, 548),
        (36, 546),
        (52, 543),
    ]
    .into_iter()
    .all(lit)
        || [
            (40, 504),
            (45, 502),
            (49, 503),
            (39, 501),
            (39, 507),
            (40, 510),
        ]
        .into_iter()
        .any(lit)
    {
        return None;
    }
    let displayed = digit(
        [
            (40, 514),
            (35, 520),
            (45, 520),
            (40, 524),
            (35, 528),
            (45, 528),
            (40, 534),
        ]
        .map(lit),
        true,
    )?;
    // Partial bars include blue, but only a full segment is cyan to the right edge.
    for row in 0_u8..7 {
        let mut filled = 0;
        for x in [36, 42, 48, 54] {
            for y in [557, 562] {
                let [r, g, b] = pixels.absolute(x, y + 20 * i32::from(row))?;
                filled += u8::from(b >= 237 && g >= 229 && b.saturating_sub(r) >= 25);
            }
        }
        if (filled >= 7) != (row < displayed) {
            return None;
        }
    }
    Some(displayed)
}

fn slot(pixels: Pixels<'_>, y: i32, ep: u8) -> Option<EgoSlot> {
    pixels.crop(Rect {
        x: 68,
        y: y - 28,
        w: 112,
        h: 58,
    })?;
    // Enabled chips are cyan, unavailable chips are grey. Do not infer the
    // state solely from the glow on the artwork or the total EP.
    let mut cyan = 0;
    let mut grey = 0;
    for row in (y - 11..y + 11).step_by(2) {
        for x in (71..92).step_by(2) {
            let [r, g, b] = pixels.absolute(x, row)?;
            if b >= 225 && g >= 218 && b.saturating_sub(r) >= 28 {
                cyan += 1;
            } else if (183..=223).contains(&r) && b.max(g).max(r) - b.min(g).min(r) < 14 {
                grey += 1;
            }
        }
    }
    let enabled = match (cyan, grey) {
        (70.., 0..=8) => true,
        (0..=8, 70..) => false,
        _ => return None,
    };
    let chip_ink = |(dx, dy)| {
        pixels
            .absolute(81 + dx, y + dy)
            .is_some_and(|[_, _, b]| b < if enabled { 182 } else { 154 })
    };
    let cost = digit(
        [(0, -8), (-3, -5), (3, -5), (0, -2), (-3, 0), (3, 0), (0, 4)].map(chip_ink),
        false,
    )?;
    if enabled && (ep < cost || !glowing_edge(pixels, y)) {
        return None;
    }
    Some(EgoSlot {
        ready: Some(enabled),
        cost: Some(cost),
        point: enabled.then(|| LogicalPoint::new(126, (y + 9) as u16)),
    })
}

// A cyan fee chip alone appears partway through the turn transition. Require
// the actual button's blue or gold upper rim as a separate readiness cue.
fn glowing_edge(pixels: Pixels<'_>, y: i32) -> bool {
    [98, 110, 122, 135, 151, 161]
        .into_iter()
        .filter(|&x| {
            let top = y - 16 - (x - 96) * 13 / 83;
            (top..top + 2).any(|line| {
                pixels.absolute(x, line).is_some_and(|[r, g, b]| {
                    (g >= 86 && b >= 117 && b.saturating_sub(r) >= 38)
                        || (g >= 100 && r >= 124 && r.saturating_sub(b) >= 36)
                })
            })
        })
        .count()
        >= 4
}
