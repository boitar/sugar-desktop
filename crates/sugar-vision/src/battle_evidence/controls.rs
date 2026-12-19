use super::{CombatView, LogicalPoint, Pixels, point, rgb};

fn white([r, g, b]: [i32; 3]) -> bool {
    r.min(g).min(b) >= 194 && (r - b).abs() <= 18
}

fn backdrop([r, g, b]: [i32; 3]) -> bool {
    r.max(g).max(b) < 155
}

/// Both active and inactive states require the actual icon, including dark
/// negative space. A hidden/locked icon must never be inferred to mean "off".
fn state(
    pixels: Pixels<'_>,
    center: i32,
    shape: &[(i32, i32)],
    holes: &[(i32, i32)],
) -> Option<bool> {
    if !holes
        .iter()
        .all(|&(x, y)| backdrop(rgb(pixels, center + x, y)))
    {
        return None;
    }
    let (mut gold, mut dim_gold, mut gray) = (0, 0, 0);
    for &(x, y) in shape {
        let [r, g, b] = rgb(pixels, center + x, y);
        if r >= 197 && g >= 161 && r - b > 27 {
            gold += 1;
        } else if r >= 155 && g >= 130 && r - b > 27 {
            dim_gold += 1;
        } else if white([r, g, b]) {
            gray += 1;
        }
    }
    if (gold + 2 >= shape.len() || (gold >= 7 && gold + dim_gold + 2 >= shape.len())) && gray <= 1 {
        Some(true)
    } else if gray + 1 >= shape.len() && gold == 0 {
        Some(false)
    } else {
        None
    }
}

pub(super) fn toolbar(pixels: Pixels<'_>, view: &mut CombatView) {
    if ![25, 37, 50]
        .into_iter()
        .all(|y| white(rgb(pixels, 1225, y)))
        || ![31, 43].into_iter().all(|y| backdrop(rgb(pixels, 1225, y)))
    {
        return;
    }

    // Chaos has the speed button. Other battles can instead show a single
    // auto toggle closer to the menu. Require crossed strokes, not a ring.
    // Include the hilts: a plain white close-X is not evidence of "off".
    const SWORDS: &[(i32, i32)] = &[
        (-7, 30),
        (7, 30),
        (-5, 33),
        (4, 33),
        (-2, 36),
        (-1, 37),
        (-3, 40),
        (3, 40),
        (-8, 45),
        (7, 45),
        (-4, 45),
        (4, 45),
        (-7, 42),
    ];
    const GAPS: &[(i32, i32)] = &[(0, 29), (-9, 37), (9, 37), (0, 45)];
    const ARROWS: &[(i32, i32)] = &[
        (-16, 30),
        (-16, 38),
        (-16, 46),
        (-10, 30),
        (-7, 32),
        (-4, 35),
        (0, 38),
        (-6, 42),
        (-12, 47),
        (4, 29),
        (10, 33),
        (15, 38),
        (7, 45),
        (0, 49),
    ];
    const ARROW_GAPS: &[(i32, i32)] = &[(-8, 38), (6, 38), (-3, 27), (-3, 49)];
    for center in [1063, 1125] {
        if let Some(enabled) = state(pixels, center, SWORDS, GAPS) {
            view.auto = Some(enabled);
            view.auto_point = Some(point(center, 38));
            if center == 1063 {
                view.speed = state(pixels, 1146, ARROWS, ARROW_GAPS);
                view.speed_point = view.speed.map(|_| point(1146, 38));
            }
            return;
        }
    }
    let lock_center = [1063, 1125, 1146].into_iter().find(|&center| {
        (center - 2..=center + 2).any(|x| (34..=40).any(|y| padlock(pixels, x, y)))
    });
    view.manual_lock = lock_center.is_some();
    if lock_center == Some(1063) {
        view.speed = state(pixels, 1146, ARROWS, ARROW_GAPS);
        view.speed_point = view.speed.map(|_| point(1146, 38));
    }
    // Suppress controls when gold or white icon strokes are merely occluded.
    // This is *not* permission to play unless the session has independently
    // reached a sortie. The two usual swords positions must both be empty.
    view.manual_toolbar = [1063, 1125].into_iter().all(|x| {
        SWORDS
            .iter()
            .all(|&(dx, y)| backdrop(rgb(pixels, x + dx, y)))
    });
}

fn padlock(pixels: Pixels<'_>, x: i32, y: i32) -> bool {
    let lit = |dx, dy| {
        let [r, g, b] = rgb(pixels, x + dx, y + dy);
        r.min(g).min(b) >= 140 && r.max(g).max(b) - r.min(g).min(b) <= 28
    };
    // The ring alone also surrounds the play and sword icons. Require the
    // padlock shackle, filled rectangular sides and its distinct lower edge.
    let side = |dx, dy| (-1..=1).any(|delta| lit(dx + delta, dy));
    let row = |dx, dy| (-1..=1).any(|delta| lit(dx, dy + delta));
    let hollow = row(0, -10)
        && side(-4, -6)
        && side(4, -6)
        && !lit(0, -6)
        && row(-3, -2)
        && row(3, -2)
        && side(-6, 2)
        && side(6, 2)
        && row(-3, 7)
        && row(3, 7)
        && !lit(-2, 4)
        && !lit(2, 4)
        && [-17, 17].into_iter().all(|dx| side(dx, 0) || side(dx, 1))
        && [-17, 17].into_iter().all(|dy| row(0, dy))
        && [(-10, 0), (10, 0), (-9, -8), (9, -8)]
            .into_iter()
            .all(|(dx, dy)| !lit(dx, dy));
    // Global zh-TW / 1080p->720p sortie renders a filled keyhole padlock inside
    // a radius-18 broken ring (side diamonds at (-17, +2) and (+17, -4)).
    let shackle = |dx, dy| {
        let [r, g, b] = rgb(pixels, x + dx, y + dy);
        r.min(g).min(b) >= 118 && r.max(g).max(b) - r.min(g).min(b) <= 28
    };
    let shackle_side = |dx, dy| (-1..=1).any(|delta| shackle(dx + delta, dy));
    let lum = |dx, dy| {
        let [r, g, b] = rgb(pixels, x + dx, y + dy);
        r.min(g).min(b)
    };
    let body_lum = lum(-3, 4).min(lum(3, 4));
    let filled = (row(0, -9) || row(0, -8))
        && shackle_side(-4, -5)
        && shackle_side(4, -5)
        && !shackle(0, -5)
        && [-4, 0, 4].into_iter().all(|dx| row(dx, -1))
        && [-4, 0, 4].into_iter().all(|dx| row(dx, 8))
        && [1, 4, 6].into_iter().all(|dy| lit(-3, dy) && lit(3, dy))
        && (1..=4).any(|dy| lum(0, dy) + 18 <= body_lum)
        && [-18, 18].into_iter().all(|dy| row(0, dy))
        && [(-10, 0), (10, 0), (-9, -8), (9, -8), (0, -14), (0, 13)]
            .into_iter()
            .all(|(dx, dy)| !lit(dx, dy));
    hollow || filled
}

pub(super) fn end_turn(pixels: Pixels<'_>) -> Option<LogicalPoint> {
    // The centre slides with the HUD. A checkmark is asymmetric; the
    // cross before "发起攻击" and the slash during animations are excluded.
    let lit = |x, y| {
        let [r, g, b] = rgb(pixels, x, y);
        r >= 190 && g >= 202 && b >= 220
    };
    let matches = |x| {
        [
            (-15, 621),
            (-9, 627),
            (-4, 634),
            (2, 629),
            (8, 622),
            (16, 614),
        ]
        .into_iter()
        .all(|(dx, y)| lit(x + dx, y))
            && [(-15, 614), (0, 620), (13, 636), (-14, 635)]
                .into_iter()
                .all(|(dx, y)| !lit(x + dx, y))
            && {
                let [r, _, b] = rgb(pixels, x, 624);
                b >= 120 && b > r + 75
            }
            && [-42, 42].into_iter().all(|dx| {
                (-3..=3).any(|off| {
                    let [r, g, b] = rgb(pixels, x + dx + off, 624);
                    b > 197 && g > 154 && r > 118
                })
            })
    };
    let mut centers = (1115..=1222).filter(|&x| matches(x));
    let first = centers.next()?;
    let last = centers.next_back().unwrap_or(first);
    (last - first <= 6).then(|| point((first + last) / 2, 624))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FRAME_BYTES, RgbaFrame, Rotation};

    #[test]
    fn circular_outline_without_a_padlock_body_cannot_authorize_manual_play() {
        let mut rgba = vec![0; FRAME_BYTES];
        let mut paint = |points: &[(i32, i32)]| {
            for &(x, y) in points {
                let index = ((y * 1280 + x) * 4) as usize;
                rgba[index..index + 3].fill(200);
            }
        };
        paint(&[(1063, 21), (1063, 55), (1046, 38), (1080, 38)]);
        paint(&[(1225, 25), (1225, 37), (1225, 50)]);
        let read = |rgba| {
            let frame = RgbaFrame::new(rgba).unwrap();
            let mut view = CombatView::default();
            toolbar(frame.view(Rotation::Normal, None), &mut view);
            view
        };
        assert!(!read(rgba.clone()).manual_lock);
        for (x, y) in [
            (0, -10),
            (-4, -6),
            (4, -6),
            (-3, -2),
            (3, -2),
            (-6, 2),
            (6, 2),
            (-3, 7),
            (3, 7),
        ] {
            let index = (((38 + y) * 1280 + 1063 + x) * 4) as usize;
            rgba[index..index + 3].fill(180);
        }
        let locked = read(rgba);
        assert!(locked.manual_lock);
        assert_eq!(locked.auto, None);
        assert_eq!(locked.auto_point, None);
    }
}
