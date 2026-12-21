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
        && (72..=190).contains(&g)
        && (148..=255).contains(&b)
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

fn backing_glow([r, g, b]: [i32; 3]) -> Option<CardKind> {
    backing([r, g, b]).or_else(|| {
        // Golden/prism/pastel/cyan-foil sheen shifts an Attack square into coral-orange
        // (~RGB(250, 144, 75)) or pale rose-pink (~RGB(174, 120, 151) / (204, 154, 182))
        // while staying clearly red-dominant (disjoint from Skill/Breakdown where b > r,
        // Power where g >= r + 24, and Status where |r - g| <= 10).
        let attack_glow = (162..=255).contains(&r)
            && (54..=165).contains(&g)
            && (45..=185).contains(&b)
            && r >= g + 48
            && r >= b + 16;
        if attack_glow {
            return Some(CardKind::Attack);
        }
        // Golden playable halo or white-sheen emerald-teal Power (強化) badge shifts
        // green/blue upward (~RGB(115, 149, 150) or ~RGB(131, 177, 127) on 凱爾肯的使徒)
        // while keeping g >= r + 24, b + 12 >= r (disjoint from yellow-lime discounted
        // `0`-cost halos ~RGB(120, 220, 82) where r - b >= 35), and b <= g + 16.
        let power_glow = (25..=145).contains(&r)
            && (115..=220).contains(&g)
            && (68..=215).contains(&b)
            && g >= r + 24
            && b + 12 >= r
            && b <= g + 16;
        if power_glow {
            return Some(CardKind::Power);
        }
        // Playable 0-cost / special / prism-foil cards shift the Skill square
        // across lavender-blue (r elevated), electric cyan (b up to 255), and
        // teal-cyan (g elevated, b still >= g + 20, unlike Power where b <= g + 16).
        let lavender_or_electric = (19..=168).contains(&r)
            && (72..=190).contains(&g)
            && (150..=255).contains(&b)
            && b > g + 45
            && b > r + 45
            && g + 40 >= r;
        let teal_foil = (45..=148).contains(&r)
            && (105..=215).contains(&g)
            && (155..=255).contains(&b)
            && g >= r + 40
            && b >= g + 20;
        (lavender_or_electric || teal_foil).then_some(CardKind::Skill)
    })
}

fn breakdown_backing([r, g, b]: [i32; 3]) -> Option<CardKind> {
    // Mental Breakdown (崩潰) and Curse (詛咒, e.g. 苦行 ~RGB(87, 33, 155) lowered)
    // cards carry a vivid violet/purple square badge.
    ((75..=215).contains(&r)
        && (20..=95).contains(&g)
        && (135..=255).contains(&b)
        && r > g + 45
        && b > g + 95
        && b > r + 35)
        .then_some(CardKind::Status)
}

fn breakdown_card(
    pixels: Pixels<'_>,
    x: i32,
    y: i32,
    dense: bool,
    lowered: bool,
) -> Option<CombatCard> {
    // Lowered/dimmed Curse (`詛咒`, e.g. 苦行) badges blend their thin white skull
    // glyph with the dark violet `(87, 33, 155)` backing down to ~RGB(162, 133, 200),
    // still ~100 units above the backing's green channel (`33`).
    let min_light = if lowered { 130 } else { 173 };
    let (anchor_x, anchor_y, _) = badge_with(pixels, x, y, false, breakdown_backing, 8, min_light)?;
    // Raised Mental Breakdown recovery cards (e.g. 自暴自棄 +0/5 崩潰) are playable
    // to cure Mental Breakdown (+33% max HP & deck unlock); they display a +X/5
    // progress counter instead of an AP numeral (0 AP) unless a cost digit is shown.
    // Lowered cards (y + 69) or cards carrying a `⊘` prohibition icon (e.g. 苦行 詛咒)
    // remain unplayable Status cards so planner still ends the turn cleanly.
    let (kind, card_cost) =
        if lowered || unplayable_prohibition_icon(pixels, anchor_x, anchor_y, dense) {
            (CardKind::Status, None)
        } else {
            let num_cost = cost(pixels, anchor_x, anchor_y, false, dense, false);
            (CardKind::Skill, Some(num_cost.unwrap_or(0)))
        };
    Some(CombatCard {
        point: point(anchor_x - 5, anchor_y + 33),
        cost: card_cost,
        kind,
        identity: identity(pixels, anchor_x, anchor_y, false),
    })
}

fn status_backing([r, g, b]: [i32; 3]) -> Option<CardKind> {
    let lo = r.min(g).min(b);
    let hi = r.max(g).max(b);
    // Allow anti-aliased outer edge pixels (~RGB(42, 40, 42)) on slightly rotated
    // lowered Status (`狀態異常`, e.g. 出血) badges while keeping strict dark-gray
    // neutrality and staying well above the dark card background (`lo <= 25`).
    ((40..=105).contains(&lo)
        && hi <= 118
        && (r - g).abs() <= 10
        && b >= g - 6
        && b <= g + 26)
        .then_some(CardKind::Status)
}

fn unplayable_prohibition_icon(pixels: Pixels<'_>, x: i32, y: i32, dense: bool) -> bool {
    let tilt = x - 640;
    let base_x = x - if dense { 19 } else { 21 } + tilt / 240;
    let base_y = y - if dense { 11 } else { 12 } - tilt / 150;
    let light = |px, py| {
        let [r, g, b] = rgb(pixels, px, py);
        let lo = r.min(g).min(b);
        let hi = r.max(g).max(b);
        lo >= 115 && hi - lo <= 28
    };
    let dark = |px, py| rgb(pixels, px, py).into_iter().max().unwrap_or(255) <= 95;
    let near_light = |cx, cy| (-1..=1).any(|oy| (-1..=1).any(|ox| light(cx + ox, cy + oy)));
    (-3..=3).any(|dy| {
        (-3..=3).any(|dx| {
            let (cx, cy) = (base_x + dx, base_y + dy);
            let ring = [(0, -7), (0, 7), (-7, 0), (7, 0)]
                .into_iter()
                .filter(|&(ox, oy)| near_light(cx + ox, cy + oy))
                .count();
            let slash = [(-3, 3), (0, 0), (3, -3)]
                .into_iter()
                .filter(|&(ox, oy)| near_light(cx + ox, cy + oy))
                .count();
            ring >= 3 && slash >= 2 && dark(cx - 4, cy - 3) && dark(cx + 4, cy + 3)
        })
    })
}

fn status_card(
    pixels: Pixels<'_>,
    x: i32,
    y: i32,
    dense: bool,
    dimmed: bool,
) -> Option<CombatCard> {
    let (anchor_x, anchor_y, kind) = badge_with(pixels, x, y, false, status_backing, 8, 173)?;
    let num_cost = cost(pixels, anchor_x, anchor_y, false, dense, dimmed);
    if num_cost.is_none() && !unplayable_prohibition_icon(pixels, anchor_x, anchor_y, dense) {
        return None;
    }
    Some(CombatCard {
        point: point(anchor_x - 5, anchor_y + 33),
        cost: num_cost,
        kind,
        identity: identity(pixels, anchor_x, anchor_y, false),
    })
}

fn badge(
    pixels: Pixels<'_>,
    expected_x: i32,
    expected_y: i32,
    large: bool,
) -> Option<(i32, i32, CardKind)> {
    badge_with(pixels, expected_x, expected_y, large, backing, 7, 173).or_else(|| {
        (!large)
            .then(|| badge_with(pixels, expected_x, expected_y, false, backing_glow, 9, 173))
            .flatten()
    })
}

fn badge_with(
    pixels: Pixels<'_>,
    expected_x: i32,
    expected_y: i32,
    large: bool,
    classify: fn([i32; 3]) -> Option<CardKind>,
    min_border: usize,
    min_light: i32,
) -> Option<(i32, i32, CardKind)> {
    let (rx, ry, scale) = if large { (3, 3, 2) } else { (12, 12, 1) };
    let mut best = None;
    let mut high_score = 0;
    for y in expected_y - ry..=expected_y + ry {
        for x in expected_x - rx..=expected_x + rx {
            let at = |dx, dy| rgb(pixels, x + dx * scale, y + dy * scale);
            let Some(kind) = classify(at(0, -5))
                .or_else(|| classify(at(-5, 0)))
                .or_else(|| classify(at(0, 5)))
                .or_else(|| classify(at(5, 0)))
            else {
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
                .filter(|&(dx, dy)| classify(at(dx, dy)) == Some(kind))
                .count();
            if border < min_border {
                continue;
            }
            let mut light = 0;
            for dy in -4..=4 {
                for dx in -4..=4 {
                    let [r, g, b] = at(dx, dy);
                    if r.min(g).min(b) >= min_light {
                        light += 1;
                    }
                }
            }
            if !(8..=53).contains(&light) {
                continue;
            }
            let outer = [(-8, 0), (8, 0), (0, -8), (0, 8)]
                .into_iter()
                .filter(|&(dx, dy)| classify(at(dx, dy)) != Some(kind))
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

#[derive(Clone, Copy)]
enum CostInk {
    White(i32),
    DiscountedGreen { dimmed: bool },
    IncreasedLitCore,
    IncreasedCoralFoil,
    IncreasedRed { dimmed: bool },
    IncreasedRoseFoil,
}

impl CostInk {
    fn matches(self, [r, g, b]: [i32; 3]) -> bool {
        match self {
            Self::White(threshold) => r.min(g).min(b) >= threshold,
            // Buffed / cost-reduced numerals render in bright lime-green
            // (~RGB(203..255, 255, 130..206)) whose blue channel stays below
            // the white threshold.
            Self::DiscountedGreen { dimmed: false } => {
                r >= 185 && g >= 240 && b >= 125 && g >= b + 35
            }
            Self::DiscountedGreen { dimmed: true } => {
                (r >= 135 && g >= 180 && b >= 90 && g >= b + 25)
                    || (r >= 58
                        && r <= 125
                        && g >= 105
                        && g <= 185
                        && b >= 72
                        && b <= 140
                        && g >= r + 32
                        && g >= b + 20)
            }
            // Lit/playable cost-increased numerals render with a bright peach-to-cream
            // core (~RGB(255, 184..255, 134..195), g >= b + 46) inside a warmer pink-red
            // halo (~RGB(255, 176..182, 139..150), g - b <= 42). Try the strict core
            // pass first so halo bleed cannot fill the hollow gaps of `2`.
            Self::IncreasedLitCore => {
                r >= 245 && g >= 183 && b >= 125 && r >= b + 48 && g >= b + 46
            }
            Self::IncreasedRed { dimmed: false } => {
                r >= 240 && g >= 140 && b >= 112 && r >= b + 45
            }
            // Lowered coral/amber foil numerals over bright red-magenta foil art
            // (~RGB(255, 136, 115) strokes vs ~RGB(230, 114, 121) gaps where g <= b).
            // Requiring g >= b + 12 cleanly isolates warm orange/amber numerals from pink art.
            Self::IncreasedCoralFoil => {
                r >= 220 && g >= 115 && b <= 135 && r >= g + 55 && g >= b + 12
            }
            // Lowered/dimmed cost-increased numerals render in rose-red
            // (~RGB(141, 73, 83)), salmon-coral (~RGB(190, 107, 95)), or
            // amber-gold (~RGB(235, 175, 110)). Keep strict r-g >= 45 & r-b >= 48
            // so warm tan/pink foil art behind amber numerals never fills hollow gaps.
            Self::IncreasedRed { dimmed: true } => {
                r >= 132 && g >= 50 && b <= 145 && r >= g + 45 && r >= b + 48
            }
            // Fallback for lowered prism-rose / cyan-glow tinted rose numerals (e.g.
            // 承諾VOW ~RGB(178, 132, 158) over violet frames where b > r + 50, or
            // 片鱗：暗 ~RGB(210, 170, 205) over cyan glow where r < g) when stricter passes fail.
            Self::IncreasedRoseFoil => {
                r >= 160 && g >= 92 && r >= g + 34 && r + 8 >= b
            }
        }
    }
}

#[derive(Clone, Copy)]
struct CostGeom {
    w: i32,
    h: i32,
    ox: i32,
    oy: i32,
}

const COST_LARGE: CostGeom = CostGeom {
    w: 16,
    h: 20,
    ox: 40,
    oy: 24,
};
const COST_NORMAL: CostGeom = CostGeom {
    w: 8,
    h: 10,
    ox: 21,
    oy: 12,
};
const COST_WIDE: CostGeom = CostGeom {
    w: 9,
    h: 11,
    ox: 22,
    oy: 10,
};
const COST_TALL: CostGeom = CostGeom {
    w: 8,
    h: 12,
    ox: 22,
    oy: 11,
};
const COST_DENSE: CostGeom = CostGeom {
    w: 7,
    h: 9,
    ox: 19,
    oy: 11,
};
const COST_DENSE_TALL: CostGeom = CostGeom {
    w: 7,
    h: 10,
    ox: 19,
    oy: 11,
};

fn cost(pixels: Pixels<'_>, x: i32, y: i32, large: bool, dense: bool, dimmed: bool) -> Option<u8> {
    let primary = if large {
        COST_LARGE
    } else if dense {
        COST_DENSE
    } else {
        COST_NORMAL
    };
    cost_pass(
        pixels,
        x,
        y,
        large,
        primary,
        CostInk::White(214),
        -2..=2,
        -2..=2,
        !dimmed,
    )
    .or_else(|| {
        if large {
            return None;
        }
        // Global zh-TW / 1080p->720p dense cards shift cost digits up ~3 px,
        // unplayable lowered cards dim white cost numerals to ~170, 6-card
        // hands can render either full-width (8x10) or tall-narrow (7x10)
        // numerals, sparse (<=4 card) hands render wider (9x11) numerals,
        // discounted costs render in bright lime-green, and cost-increased or
        // prism-foil cards tint lowered digits rose-red/coral/amber-gold.
        let geoms: &[CostGeom] = if dense {
            &[COST_DENSE, COST_NORMAL, COST_DENSE_TALL]
        } else {
            &[COST_NORMAL, COST_WIDE, COST_TALL]
        };
        let inks: &[CostInk] = if dimmed {
            &[
                CostInk::White(152),
                CostInk::DiscountedGreen { dimmed: true },
                CostInk::IncreasedCoralFoil,
                CostInk::IncreasedRed { dimmed: true },
                CostInk::IncreasedRoseFoil,
            ]
        } else {
            &[
                CostInk::White(214),
                CostInk::DiscountedGreen { dimmed: false },
                CostInk::IncreasedLitCore,
                CostInk::IncreasedRed { dimmed: false },
            ]
        };
        for &ink in inks {
            for &geom in geoms {
                if let Some(n) =
                    cost_pass(pixels, x, y, false, geom, ink, -3..=3, -5..=4, !dimmed)
                {
                    return Some(n);
                }
            }
        }
        None
    })
}

#[allow(clippy::too_many_arguments)]
fn cost_pass(
    pixels: Pixels<'_>,
    x: i32,
    y: i32,
    large: bool,
    geom: CostGeom,
    ink: CostInk,
    dx_range: std::ops::RangeInclusive<i32>,
    dy_range: std::ops::RangeInclusive<i32>,
    allow_zero: bool,
) -> Option<u8> {
    // The hand is a fan: each cost digit is tilted with its card.
    let tilt = if large { 0 } else { x - 640 };
    let (w, h) = (geom.w, geom.h);
    let center_x = x - geom.ox + tilt / 240;
    let center_y = y - geom.oy - tilt / 150;
    let mut counts = [0_u8; 10];
    for dy in dy_range {
        for dx in dx_range.clone() {
            let read = |u: i32, v: i32| {
                let px = center_x + dx + (u * w - v * h * tilt / 3000) / 10;
                let py = center_y + dy + (v * h + u * w * tilt / 3000) / 10;
                ink.matches(rgb(pixels, px, py))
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
    // Lowered unplayable cards (`dimmed == true`, y + 69) can never have a 0 AP
    // cost (0-cost cards stay raised even at 0 AP). Suppressing `0` stops bright
    // golden borders (e.g. lowered `3 片鱗：明`) from closing into a fake `0` loop.
    if !allow_zero {
        counts[0] = 0;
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
    let rows = if !large && y + 68 >= 688 {
        [12, 17, 22, 27, 32, 37, 42, 47]
    } else {
        [12, 20, 28, 36, 44, 52, 60, 68]
    };
    for dy in rows {
        let mut prev = luma(-25, dy);
        for dx in [-15, -5, 5, 15] {
            let next = luma(dx, dy);
            result = (result << 1) | u32::from(next > prev);
            prev = next;
        }
    }
    result
}

fn card(
    pixels: Pixels<'_>,
    x: i32,
    y: i32,
    large: bool,
    dense: bool,
    dimmed: bool,
) -> Option<CombatCard> {
    let (anchor_x, anchor_y, kind) = badge(pixels, x, y, large)?;
    let cost = cost(pixels, anchor_x, anchor_y, large, dense, dimmed);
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
    // Unplayable cards at low/zero AP settle ~69 px lower with dimmed numerals;
    // reading them lets feedback verify played cards and planner end the turn.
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
        *entry = card(pixels, x, y, false, count >= 6, false)
            .or_else(|| {
                // Lowered unplayable cards settle +68..+70 px below the playable curve.
                // Cards carrying an explicit `⊘` prohibition icon (e.g. passive held
                // tokens like Roswita's 劍穗) are unplayable regardless of badge colour,
                // so mark them `CardKind::Status` so planner still ends turn cleanly.
                card(pixels, x, y + 69, false, count >= 6, true).and_then(|mut c| {
                    if c.cost.is_some() {
                        Some(c)
                    } else if unplayable_prohibition_icon(
                        pixels,
                        i32::from(c.point.0[0]) + 5,
                        i32::from(c.point.0[1]) - 33,
                        count >= 6,
                    ) {
                        c.kind = CardKind::Status;
                        Some(c)
                    } else {
                        None
                    }
                })
            })
            .or_else(|| {
                // Status/curse cards (e.g. Bleed / Wound / 狀態異常) carry a dark gray
                // status badge with either a numeric cost or a ⊘ prohibition mark.
                status_card(pixels, x, y, count >= 6, false)
                    .or_else(|| status_card(pixels, x, y + 69, count >= 6, true))
            })
            .or_else(|| {
                // Mental Breakdown (崩潰) and Curse (詛咒) cards carry a violet badge.
                breakdown_card(pixels, x, y, count >= 6, false)
                    .or_else(|| breakdown_card(pixels, x, y + 69, count >= 6, true))
            });
    }
    cards
}

pub(super) fn choices(pixels: Pixels<'_>) -> [Option<CombatCard>; 4] {
    // A lone centre badge can also be an occluded three-card choice.
    for centers in [&[127, 432, 738, 1043][..], &[264, 586, 908], &[425, 747]] {
        let mut slots = [None; 4];
        for (index, &x) in centers.iter().enumerate() {
            slots[index] = card(pixels, x, 235, true, false, false);
        }
        if slots[..centers.len()].iter().all(Option::is_some) {
            return slots;
        }
    }
    [None; 4]
}
