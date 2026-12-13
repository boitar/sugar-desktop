//! Observe the portrait pins at visible hand group boundaries. Pins can be
//! hidden, and different team members share a border color.
use super::{Pixels, point, rgb};
use sugar_core::{LogicalPoint, combat::CombatCard};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ink {
    Blue,
    Rose,
    Amber,
}

fn outline([r, g, b]: [i32; 3]) -> Option<Ink> {
    if b >= 150 && g >= 84 && b >= g + 24 && g >= r + 40 {
        Some(Ink::Blue)
    } else if r >= 150 && r >= g + 80 && r >= b + 55 && g <= 105 {
        Some(Ink::Rose)
    } else if r >= 155 && (67..=190).contains(&g) && r >= g + 30 && b < 49 {
        Some(Ink::Amber)
    } else {
        None
    }
}

fn stroke(pixels: Pixels<'_>, x: i32, y: i32, color: Ink) -> u8 {
    let hit = |dx, dy| outline(rgb(pixels, x + dx, y + dy)) == Some(color);
    if hit(0, 0) {
        3
    } else if [(-1, 0), (1, 0), (0, -1), (0, 1)]
        .into_iter()
        .any(|(dx, dy)| hit(dx, dy))
    {
        2
    } else if ([-2, -1, 0, 1, 2])
        .into_iter()
        .any(|dy| (-2..=2).any(|dx| hit(dx, dy)))
    {
        1
    } else {
        0
    }
}

fn pin_score(pixels: Pixels<'_>, x: i32, y: i32) -> Option<u8> {
    // Find the same ink at each cheek before searching the expensive
    // outline. Unrelated card text and damage particles rarely reach here.
    let color = (-2..=2).find_map(|dx| outline(rgb(pixels, x - 21 + dx, y)))?;
    if !(-2..=2).any(|dx| outline(rgb(pixels, x + 21 + dx, y)) == Some(color)) {
        return None;
    }
    let check = |dx, dy| stroke(pixels, x + dx, y + dy, color);
    let tip = [-4, -2, 0, 2, 4]
        .into_iter()
        .map(|dx| check(dx, 27))
        .max()?;
    if tip == 0 {
        return None;
    }
    // Require negative space around the outline. A single-color animation
    // or illuminated rectangle can otherwise hit every positive sample.
    if [
        (-18, -21),
        (18, -21),
        (-20, 18),
        (20, 18),
        (-13, 27),
        (13, 27),
    ]
    .into_iter()
    .filter(|&(dx, dy)| outline(rgb(pixels, x + dx, y + dy)) == Some(color))
    .count()
        > 1
    {
        return None;
    }
    let mut score = tip;
    for (dx, dy) in [
        (0, -21),
        (-14, -15),
        (14, -15),
        (-20, -6),
        (20, -6),
        (-21, 0),
        (21, 0),
        (-19, 9),
        (19, 9),
        (-14, 17),
        (14, 17),
        (-8, 22),
        (8, 22),
    ] {
        let weight = check(dx, dy);
        if weight == 0 {
            return None;
        }
        score += weight;
    }
    Some(score)
}

fn find(pixels: Pixels<'_>, card: CombatCard) -> Option<LogicalPoint> {
    let [card_x, card_y] = card.point.0.map(i32::from);
    let mut best: Option<(u8, i32, i32)> = None;
    let mut conflict: Option<(u8, i32, i32)> = None;
    let separated =
        |a: (u8, i32, i32), b: (u8, i32, i32)| a.1.abs_diff(b.1) > 7 || a.2.abs_diff(b.2) > 7;
    // CombatCard.point sits below the small card-type glyph. The pin is
    // anchored above the card's left edge, even when the hand fans out.
    for y in card_y - 124..=card_y - 81 {
        for x in card_x - 57..=card_x - 25 {
            let Some(score) = pin_score(pixels, x, y) else {
                continue;
            };
            let sample = (score, x, y);
            if best.is_none_or(|b| score > b.0) {
                if let Some(b) = best
                    && separated(b, sample)
                    && conflict.is_none_or(|c| b.0 > c.0)
                {
                    conflict = Some(b);
                }
                best = Some(sample);
            } else if best.is_some_and(|b| separated(b, sample))
                && conflict.is_none_or(|c| score > c.0)
            {
                conflict = Some(sample);
            }
        }
    }
    best.filter(|b| conflict.is_none_or(|c| !separated(*b, c) || c.0 + 4 < b.0))
        .map(|(_, x, y)| point(x, y))
}

pub(super) fn read(
    pixels: Pixels<'_>,
    hand: &[Option<CombatCard>; 10],
) -> [Option<LogicalPoint>; 10] {
    let found = hand.map(|slot| slot.and_then(|card| find(pixels, card)));
    std::array::from_fn(|i| {
        found[i].filter(|point| {
            !found.iter().enumerate().any(|(j, other)| {
                i != j
                    && other.is_some_and(|p| {
                        point.0[0].abs_diff(p.0[0]) <= 8 && point.0[1].abs_diff(p.0[1]) <= 8
                    })
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RgbaFrame, Rotation};
    use sugar_core::combat::CardKind;

    #[test]
    fn saturated_hud_without_pin_geometry_never_claims_a_slot() {
        const WIDTH: usize = 1280;
        let mut rgba = vec![0_u8; WIDTH * 720 * 4];
        for y in 474..539 {
            for x in 326..408 {
                rgba[((y * WIDTH + x) * 4)..((y * WIDTH + x) * 4 + 4)]
                    .copy_from_slice(&[0, 164, 226, 255]);
            }
        }
        let frame = RgbaFrame::new(rgba).unwrap();
        let mut hand = [None; 10];
        hand[0] = Some(CombatCard {
            point: point(409, 603),
            cost: Some(1),
            kind: CardKind::Attack,
            identity: 1,
        });
        assert_eq!(read(frame.view(Rotation::Normal, None), &hand), [None; 10]);
    }

    #[test]
    #[ignore = "requires the original mainland battle frames"]
    fn visible_pins_in_real_hands_point_to_boundary_slots_only() {
        let corpus = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
        for (file, expected) in [
            (
                "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png",
                &[(0, 272, 516), (4, 862, 501)][..],
            ),
            (
                "checks/evidence/20261122-s5-reliable-completion/国服/1795400467-58de1bfe/操作后/004692-003935.png",
                &[(1, 419, 499), (2, 566, 491)],
            ),
            (
                "checks/evidence/20261122-s5-reliable-completion/国服/1795402569-1d3f8d61/操作后/004738-000435.png",
                &[(0, 265, 519), (1, 386, 502), (3, 632, 488)],
            ),
            (
                "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000030-001174.png",
                &[(1, 332, 513), (5, 650, 490)],
            ),
        ] {
            let image = image::open(corpus.join(file)).unwrap().into_rgba8();
            let frame = RgbaFrame::new(image.into_raw()).unwrap();
            let pixels = frame.view(Rotation::Normal, None);
            let count = super::super::counters::hand_count(pixels).unwrap();
            let hand = super::super::cards::hand(pixels, count);
            let found = read(pixels, &hand);
            for (slot, marker) in found.iter().enumerate() {
                let wanted = expected.iter().find(|entry| entry.0 == slot);
                match (marker, wanted) {
                    (None, None) => {}
                    (Some(marker), Some(&(_, x, y))) => {
                        assert!(
                            marker.0[0].abs_diff(x) <= 5,
                            "{file}: slot {slot}, {marker:?}"
                        );
                        assert!(
                            marker.0[1].abs_diff(y) <= 5,
                            "{file}: slot {slot}, {marker:?}"
                        );
                    }
                    _ => panic!("{file}: slot {slot}, markers {found:?}, expected {expected:?}"),
                }
            }
        }
    }
}
