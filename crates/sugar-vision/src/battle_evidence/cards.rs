use super::{Pixels, counters, point, rgb};
use sugar_core::combat::{CardKind, CombatCard};

/// Card-type glyphs have a coloured square around a white mark. Check the
/// backing *and* the white strokes. Neither rarity glow nor card art suffices.
fn backing([r, g, b]: [i32; 3]) -> Option<CardKind> {
    if (139..=226).contains(&r)
        && (29..=106).contains(&g)
        && (35..=131).contains(&b)
        && r > g + 78
        && r > b + 50
    {
        Some(CardKind::Attack)
    } else if (19..=132).contains(&r)
        && (72..=175).contains(&g)
        && (148..=228).contains(&b)
        && b > g + 27
        && g > r + 23
    {
        Some(CardKind::Skill)
    } else if (25..=69).contains(&r)
        && (91..=146).contains(&g)
        && (68..=133).contains(&b)
        && g > r + 46
        && g > b + 3
    {
        Some(CardKind::Power)
    } else {
        None
    }
}

fn badge(
    pixels: Pixels<'_>,
    expected_x: i32,
    expected_y: i32,
    large: bool,
) -> Option<(i32, i32, CardKind)> {
    let (rx, ry, scale) = if large { (3, 3, 2) } else { (12, 10, 1) };
    let mut best = None;
    let mut high_score = 0;
    for y in expected_y - ry..=expected_y + ry {
        for x in expected_x - rx..=expected_x + rx {
            let at = |dx, dy| rgb(pixels, x + dx * scale, y + dy * scale);
            let Some(kind) = backing(at(0, -5)).or_else(|| backing(at(-5, 0))) else {
                continue;
            };
            let edge = [
                (0, -5),
                (3, -5),
                (5, -5),
                (5, -2),
                (5, 1),
                (5, 4),
                (2, 5),
                (-1, 5),
                (-4, 5),
                (-5, 3),
                (-5, 0),
                (-5, -3),
                (-5, -5),
                (-3, -5),
            ];
            let border = edge
                .into_iter()
                .filter(|&(dx, dy)| backing(at(dx, dy)) == Some(kind))
                .count();
            if border < 7 {
                continue;
            }
            let mut light = 0;
            for dy in -4..=4 {
                for dx in -4..=4 {
                    let [r, g, b] = at(dx, dy);
                    if r.min(g).min(b) >= 173 {
                        light += 1;
                    }
                }
            }
            if !(8..=53).contains(&light) {
                continue;
            }
            let outer = [(-8, 0), (8, 0), (0, -8), (0, 8)]
                .into_iter()
                .filter(|&(dx, dy)| backing(at(dx, dy)) != Some(kind))
                .count();
            if outer < 2 {
                continue;
            }
            let score = (border as i32) * 4 + (outer as i32) * 5
                - (x - expected_x).abs()
                - (y - expected_y).abs();
            if score > high_score {
                high_score = score;
                best = Some((x, y, kind));
            }
        }
    }
    best
}

fn cost(pixels: Pixels<'_>, x: i32, y: i32, large: bool, dense: bool) -> Option<u8> {
    // The hand is a fan: each cost digit is tilted with its card.
    let tilt = if large { 0 } else { x - 640 };
    let (w, h) = if large {
        (16, 20)
    } else if dense {
        (7, 9)
    } else {
        (8, 10)
    };
    let center_x = x - if large {
        40
    } else if dense {
        19
    } else {
        21
    } + tilt / 240;
    let center_y =
        y - if large {
            24
        } else if dense {
            11
        } else {
            12
        } - tilt / 150;
    let mut counts = [0_u8; 10];
    for dy in -2..=2 {
        for dx in -2..=2 {
            let read = |u: i32, v: i32| {
                let px = center_x + dx + (u * w - v * h * tilt / 3000) / 10;
                let py = center_y + dy + (v * h + u * w * tilt / 3000) / 10;
                let [r, g, b] = rgb(pixels, px, py);
                r.min(g).min(b) >= 214
            };
            let closed = read(-8, 0)
                && read(8, 0)
                && !read(0, 0)
                && read(0, -8)
                && read(0, 8)
                && read(-4, -8)
                && read(4, 8)
                && !read(0, 4)
                && !read(0, -4);
            let two = read(0, -8)
                && read(0, 8)
                && read(0, 0)
                && read(8, -5)
                && read(-8, 5)
                && !read(-7, -2)
                && !read(7, 2);
            if closed {
                counts[0] += 2;
            }
            if let Some(n) = if two {
                Some(2)
            } else {
                counters::numeral(read)
            } {
                counts[n as usize] += 1;
            }
        }
    }
    let (value, &hits) = counts.iter().enumerate().max_by_key(|&(_, n)| n)?;
    (hits >= 3
        && counts
            .iter()
            .enumerate()
            .all(|(i, &other)| i == value || other + 1 < hits))
    .then_some(value as u8)
}

/// 32 comparisons inside the visible illustration; avoids animated borders
/// and the neighbouring card, including when ten cards overlap.
fn identity(pixels: Pixels<'_>, x: i32, y: i32, large: bool) -> u32 {
    let scale = if large { 2 } else { 1 };
    let mut result = 0;
    let luma = |dx, dy| {
        let [r, g, b] = rgb(pixels, x + dx * scale, y + dy * scale);
        r + g * 2 + b
    };
    for dy in (12..=68).step_by(8) {
        let mut prev = luma(-25, dy);
        for dx in [-15, -5, 5, 15] {
            let next = luma(dx, dy);
            result = (result << 1) | u32::from(next > prev);
            prev = next;
        }
    }
    result
}

fn card(pixels: Pixels<'_>, x: i32, y: i32, large: bool, dense: bool) -> Option<CombatCard> {
    let (anchor_x, anchor_y, kind) = badge(pixels, x, y, large)?;
    let cost = cost(pixels, anchor_x, anchor_y, large, dense);
    if cost.is_none() && (anchor_x - x).abs() + (anchor_y - y).abs() > 11 {
        return None;
    }
    let (x, y) = (anchor_x, anchor_y);
    Some(CombatCard {
        point: if large {
            point(x + 54, 359)
        } else {
            point(x - 5, y + 33)
        },
        cost,
        kind,
        identity: identity(pixels, x, y, large),
    })
}

pub(super) fn hand(pixels: Pixels<'_>, count: u8) -> [Option<CombatCard>; 10] {
    // Use the count only to seed a local search. A lowered or departing
    // card without a verified badge is never offered to the decision maker.
    let stride = match count {
        0..=4 => 176,
        5 => 144,
        6 => 120,
        7 => 105,
        8 => 92,
        9 => 78,
        _ => 71,
    };
    let mut cards = [None; 10];
    for (slot, entry) in cards.iter_mut().enumerate().take(count as usize) {
        let x = 611 + (2 * slot as i32 + 1 - count as i32) * stride / 2;
        let y = if count <= 4 {
            555 + (x - 640).pow(2) / 5000
        } else {
            558 + (x - 610).pow(2) / 4470
        };
        *entry = card(pixels, x, y, false, count >= 6);
    }
    cards
}

pub(super) fn choices(pixels: Pixels<'_>) -> [Option<CombatCard>; 4] {
    // A lone centre badge can also be an occluded three-card choice.
    for centers in [&[127, 432, 738, 1043][..], &[264, 586, 908], &[425, 747]] {
        let mut slots = [None; 4];
        for (index, &x) in centers.iter().enumerate() {
            slots[index] = card(pixels, x, 235, true, false);
        }
        if slots[..centers.len()].iter().all(Option::is_some) {
            return slots;
        }
    }
    [None; 4]
}
