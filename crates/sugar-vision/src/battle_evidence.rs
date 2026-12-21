//! Optional combat probes. Called only for confirmed battle frames, never by
//! the frozen page reader. The deck counter gates all HUD controls: story,
//! reward and lock icons can occupy the same coordinates as the auto toggle.
mod cards;
mod controls;
mod counters;
mod enemy_status;
mod owner_markers;
pub(crate) mod team;
#[cfg(test)]
mod tests;

use crate::Pixels;
use sugar_core::{
    LogicalPoint,
    combat::{CombatView, MAX_ENEMIES},
};

fn rgb(pixels: Pixels<'_>, x: i32, y: i32) -> [i32; 3] {
    pixels.absolute(x, y).unwrap_or_default().map(i32::from)
}

fn point(x: i32, y: i32) -> LogicalPoint {
    LogicalPoint::new(x as u16, y as u16)
}

impl crate::RgbaFrame {
    /// Read the bottom HUD alone when manual collection has no battle probes.
    pub fn battle_hand_count(&self, rotation: sugar_core::Rotation) -> Option<u8> {
        let rotation = match rotation {
            sugar_core::Rotation::Normal => crate::Rotation::Normal,
            sugar_core::Rotation::Reversed => crate::Rotation::Reversed,
        };
        counters::hand_count(self.view(rotation, None))
    }
}

/// Language-independent detector for in-battle card-choice popups (2–4 centre
/// cards) and bottom-hand selection/discard overlays (e.g. Global zh-TW
/// `"請選擇最多1張想要丟棄的卡牌"`). Requires the top-right `[隱藏 👁]` pill
/// paired with either centre choices or bottom-hand choice controls.
pub(crate) fn is_battle_choice_overlay(pixels: Pixels<'_>) -> bool {
    if !controls::hide_pill(pixels) {
        return false;
    }
    if cards::choices(pixels).iter().flatten().count() >= 2 {
        return true;
    }
    counters::hand_count(pixels).is_some()
        && (controls::select_all_pill(pixels) || controls::choice_confirm_present(pixels))
}

pub(super) fn read(pixels: Pixels<'_>, choice: bool) -> CombatView {
    let mut view = CombatView::default();
    if choice {
        view.choices = cards::choices(pixels);
        if view.choices.iter().all(Option::is_none) {
            view.hand_count = counters::hand_count(pixels);
            if let Some(confirm) = controls::choice_confirm_enabled(pixels) {
                view.choice_tap = Some(confirm);
            } else if let Some(count) = view.hand_count {
                // Lifting a selected card out of the bottom fan leaves fewer
                // cards in the lower row while the counter still reports the
                // total hand size. Pick whichever fan count reads the most cards.
                let mut best_hand = [None; 10];
                let mut best_hits = 0usize;
                for try_count in (count.saturating_sub(2).max(1)..=count).rev() {
                    let candidate = cards::hand(pixels, try_count);
                    let hits = candidate.iter().flatten().count();
                    if hits > best_hits {
                        best_hits = hits;
                        best_hand = candidate;
                    }
                }
                view.hand = best_hand;
                view.choice_tap = view
                    .hand
                    .iter()
                    .flatten()
                    .max_by_key(|c| (c.cost.is_some(), c.cost.unwrap_or(0)))
                    .map(|c| c.point)
                    .or_else(|| controls::select_all_pill(pixels).then(|| point(95, 95)));
            } else if controls::select_all_pill(pixels) {
                view.choice_tap = Some(point(95, 95));
            }
        }
    } else {
        let Some(count) = counters::hand_count(pixels) else {
            return view;
        };
        view.hand_count = Some(count);
        view.ap = counters::actions(pixels);
        view.team_vitals = team::vitals(pixels);
        controls::toolbar(pixels, &mut view);
        view.end_turn = controls::end_turn(pixels);
        if view.end_turn.is_some() {
            view.hand = cards::hand(pixels, count);
            view.owner_markers = owner_markers::read(pixels, &view.hand);
            enemies(pixels, &mut view);
        }
    }
    // Exclude volatile artwork, glows, damage numbers and rotating auto rings.
    // The separate per-card fingerprint can tolerate small Hamming distances.
    let mut signature = 0_u64;
    for card in view.hand.iter().chain(&view.choices) {
        let bits = card.map_or(0, |c| {
            ((c.kind as u64 + 1) << 4) | u64::from(c.cost.unwrap_or(15))
        });
        signature = signature.wrapping_mul(257).wrapping_add(bits);
    }
    if let Some(tap) = view.choice_tap {
        signature = signature
            .wrapping_mul(257)
            .wrapping_add((u64::from(tap.0[0]) << 10) | u64::from(tap.0[1]))
            .max(1);
    }
    if !choice || signature != 0 {
        view.signature = signature
            .wrapping_mul(257)
            .wrapping_add(
                u64::from(view.hand_count.unwrap_or(15)) * 16 + u64::from(view.ap.unwrap_or(15)),
            )
            .max(1);
    }
    view
}

/// Locate the left edge of a 6 px enemy HP stripe and its adjacent intent
/// diamond. A shield obscures the HP colour but has its own cyan upper edge.
fn enemies(pixels: Pixels<'_>, view: &mut CombatView) {
    let pink_color =
        |[r, g, b]: [i32; 3]| r > 223 && (66..=107).contains(&g) && (113..=163).contains(&b);
    let boss_pink_color = |[r, g, b]: [i32; 3]| {
        (r > 223 && (35..=65).contains(&g) && (113..=170).contains(&b))
            // Shielded Boss bars tint darker magenta (~RGB(181, 31, 102)..RGB(193, 42, 121))
            // behind their cyan shield outline.
            || ((170..=223).contains(&r)
                && (26..=62).contains(&g)
                && (96..=150).contains(&b)
                && r >= g + 125
                && b >= g + 58)
    };
    let shield_color =
        |[r, g, b]: [i32; 3]| r < 31 && (126..=173).contains(&g) && (191..=239).contains(&b);
    let empty_color = |[r, g, b]: [i32; 3]| {
        let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
        let neutral = lo >= 42 && hi <= 92 && hi - lo <= 16;
        // Shielded enemies tint the empty portion of the HP bar steel-blue
        // (~RGB(42, 67, 121)) behind a cyan outer border.
        let shielded = (34..=58).contains(&r)
            && (58..=82).contains(&g)
            && (108..=142).contains(&b)
            && b >= g + 42
            && g >= r + 18;
        neutral || shielded
    };
    let pink = |x, y| pink_color(rgb(pixels, x, y));
    let boss_pink = |x, y| boss_pink_color(rgb(pixels, x, y));
    let shield = |x, y| shield_color(rgb(pixels, x, y));
    let empty = |x, y| empty_color(rgb(pixels, x, y));
    let cap = |x, y| {
        rgb(pixels, x, y).into_iter().min().unwrap_or(0) >= 220 && empty(x + 3, y)
    };
    let track = |x, y| pink(x, y) || empty(x, y) || cap(x, y);
    let boss_track = |x, y| boss_pink(x, y) || empty(x, y) || cap(x, y);
    let mut used = 0;
    let mut last_x = 514;
    // Each eligible stripe has at least 13 pixels. Probe in strides, then
    // refine the left edge. Keep the full y range for raised rear targets.
    let mut probe = 515;
    // Five enemies can push the last stripe to x=1130, a split pair to 1137.
    const LAST_STRIPE: i32 = 1137;
    while probe <= LAST_STRIPE + 7 && used < MAX_ENEMIES {
        // Adjacent samples along the upper border must share a colour.
        // Top-anchored Boss bars sit as high as y=33..34 under a 1 px cyan shield border.
        for y in 32..=335 {
            let pixel = rgb(pixels, probe, y);
            let is_pink = pink_color(pixel);
            let is_boss = !is_pink && boss_pink_color(pixel);
            let is_shield = !is_pink && !is_boss && shield_color(pixel);
            let is_empty = !is_pink && !is_boss && !is_shield && empty_color(pixel);
            if !is_pink && !is_boss && !is_shield && !is_empty {
                continue;
            }
            let mut x = probe;
            let same = |px| {
                if is_pink {
                    pink(px, y)
                } else if is_boss {
                    boss_pink(px, y)
                } else if is_shield {
                    shield(px, y)
                } else {
                    empty(px, y)
                        || pink(px, y)
                        || boss_pink(px, y)
                        || rgb(pixels, px, y).into_iter().min().unwrap_or(0) >= 220
                }
            };
            while x > 515 && same(x - 1) {
                x -= 1;
            }
            if !(515..=LAST_STRIPE).contains(&x) || x <= last_x {
                continue;
            }
            let stripe = if is_pink {
                let full = !pink(x - 1, y)
                    && !pink(x + 5, y - 1)
                    && pink(x + 12, y)
                    && pink(x + 12, y + 3)
                    && !pink(x + 12, y + 6);
                let low_hp = !pink(x - 1, y)
                    && !pink(x + 1, y - 1)
                    && pink(x + 2, y)
                    && pink(x + 4, y + 3)
                    && !pink(x + 4, y + 6)
                    && track(x + 17, y)
                    && track(x + 17, y + 3)
                    && !track(x + 17, y + 6)
                    && track(x + 30, y + 2);
                full || low_hp
            } else if is_boss {
                let full = !boss_pink(x - 1, y)
                    && !boss_pink(x + 5, y - 1)
                    && boss_pink(x + 12, y)
                    && boss_pink(x + 12, y + 4)
                    && !boss_pink(x + 12, y + 9);
                let low_hp = !boss_pink(x - 1, y)
                    && !boss_pink(x + 1, y - 1)
                    && boss_pink(x + 2, y)
                    && boss_pink(x + 4, y + 4)
                    && !boss_pink(x + 4, y + 9)
                    && boss_track(x + 17, y)
                    && boss_track(x + 17, y + 4)
                    && !boss_track(x + 17, y + 9)
                    && boss_track(x + 30, y + 2);
                full || low_hp
            } else if is_shield {
                !shield(x - 1, y) && shield(x + 12, y) && shield(x + 20, y)
            } else {
                // Ultra-low HP (<2%): pink fill shrinks to 0-2 px / white damage cap,
                // leaving the dark-bordered empty gray HP track + countdown diamond.
                !empty(x + 12, y - 1)
                    && !empty(x + 40, y - 1)
                    && empty(x + 12, y)
                    && empty(x + 12, y + 3)
                    && !empty(x + 12, y + 6)
                    && empty(x + 40, y + 2)
                    && !empty(x + 40, y + 6)
                    && !empty(x + 60, y - 1)
                    && empty(x + 60, y + 2)
                    && !empty(x + 60, y + 6)
            };
            if !stripe {
                continue;
            }
            let red = |px, py| {
                let [r, g, b] = rgb(pixels, px, py);
                r >= 155 && g <= 92 && b >= 70 && r >= g + 105
            };
            let boss_red = |px, py| {
                let [r, g, b] = rgb(pixels, px, py);
                r >= 145 && g <= 92 && b >= 68 && r >= g + 100
            };
            let diamond =
                |dx: i32, dy: i32| (0..=5).any(|offset| red(x - 24 + dx, y + 7 + dy + offset));
            // A wide hit banner can cross one scan line above a genuine
            // diamond. Reject a solid flash only if both lines are red.
            let solid = [-20, -12]
                .into_iter()
                .all(|dy| red(x - 36, y + dy) && red(x - 12, y + dy));
            let standard = !is_boss
                && !solid
                && (-7..=8).any(|offset| {
                    diamond(0, -21 + offset)
                        && diamond(-12, -9 + offset)
                        && diamond(12, -9 + offset)
                });
            let boss = (is_boss || is_empty) && boss_diamond(&boss_red, x, y);
            let stunned = if is_boss {
                boss_stunned_diamond(pixels, x, y)
            } else {
                stunned_diamond(pixels, x, y) || (is_empty && boss_stunned_diamond(pixels, x, y))
            };
            if !standard && !boss && !(!is_boss && compact_diamond(&red, x, y)) && !stunned {
                continue;
            }
            // High, compact enemies can be airborne. Their centre is above
            // the normal minimum; aiming at y=317 can fall below the body.
            let top = if standard || boss || stunned { 317 } else { 259 };
            view.enemies[used] = Some(if is_boss {
                point(x + 100, (y + 200).clamp(top, 404))
            } else {
                point(x + 67, (y + 181).clamp(top, 404))
            });
            view.enemy_counts[used] = (!stunned)
                .then(|| {
                    let (cx, cy) = if is_boss {
                        (x - 32, y + 9)
                    } else {
                        (x - 26, y + 8)
                    };
                    counters::countdown(pixels, cx, cy)
                })
                .flatten();
            view.enemy_vitals[used] = enemy_status::read(pixels, x, y, is_pink || is_boss);
            used += 1;
            last_x = x;
            probe = x + if is_boss { 200 } else { 96 };
            break;
        }
        probe += 3;
    }
}

// Boss enemies display a larger magenta-bordered countdown diamond (~54 px tall)
// immediately left of their hot-pink HP stripe. Its interior turns solid bright
// pink when the countdown drops low, so verify the four outer diamond corners
// stay non-red rather than requiring a hollow center.
fn boss_diamond(red: &impl Fn(i32, i32) -> bool, x: i32, y: i32) -> bool {
    let hit = |px: i32, py: i32| {
        (-2..=2).any(|ox| (-2..=2).any(|oy| red(px + ox, py + oy)))
    };
    (x - 36..=x - 28).any(|cx| {
        (y + 6..=y + 12).any(|cy| {
            hit(cx, cy - 26)
                && hit(cx, cy + 26)
                && hit(cx - 28, cy)
                && hit(cx + 28, cy)
                && !red(cx - 22, cy - 22)
                && !red(cx + 22, cy - 22)
                && !red(cx - 22, cy + 22)
        })
    })
}

fn boss_stunned_diamond(pixels: Pixels<'_>, x: i32, y: i32) -> bool {
    let white = |px, py| {
        let [r, g, b] = rgb(pixels, px, py);
        r.min(g).min(b) >= 145 && r.max(g).max(b) - r.min(g).min(b) <= 28
    };
    let dark = |px, py| rgb(pixels, px, py).into_iter().max().unwrap_or(255) <= 98;
    let arm = |cx, cy, dx, dy| {
        (-2..=2).any(|ox| (-2..=2).any(|oy| white(cx + dx + ox, cy + dy + oy)))
    };
    (x - 36..=x - 28).any(|cx| {
        (y + 6..=y + 12).any(|cy| {
            arm(cx, cy, 0, 0)
                && arm(cx, cy, -6, -6)
                && arm(cx, cy, 6, -6)
                && arm(cx, cy, -6, 6)
                && arm(cx, cy, 6, 6)
                && [(0, -14), (0, 14), (-14, 0), (14, 0)]
                    .into_iter()
                    .all(|(dx, dy)| dark(cx + dx, cy + dy))
        })
    })
}

// Stunned / broken enemies replace the red countdown diamond with a dark
// diamond containing a white × left of the HP bar.
fn stunned_diamond(pixels: Pixels<'_>, x: i32, y: i32) -> bool {
    let white = |px, py| {
        let [r, g, b] = rgb(pixels, px, py);
        r.min(g).min(b) >= 145 && r.max(g).max(b) - r.min(g).min(b) <= 28
    };
    let dark = |px, py| rgb(pixels, px, py).into_iter().max().unwrap_or(255) <= 98;
    let arm = |cx, cy, dx, dy| {
        (-1..=1).any(|ox| (-1..=1).any(|oy| white(cx + dx + ox, cy + dy + oy)))
    };
    (x - 27..=x - 24).any(|cx| {
        (y + 5..=y + 8).any(|cy| {
            arm(cx, cy, 0, 0)
                && arm(cx, cy, -4, -4)
                && arm(cx, cy, 4, -4)
                && arm(cx, cy, -4, 4)
                && arm(cx, cy, 4, 4)
                && [(0, -5), (0, 5), (-6, 0), (6, 0), (0, -12), (0, 11)]
                    .into_iter()
                    .all(|(dx, dy)| dark(cx + dx, cy + dy))
        })
    })
}

// Compact intent diamonds sit further left of the stripe. Require the apex,
// both descending edges and at least one long edge: the other edge can be
// behind an adjacent enemy's damage glow. A solid red flash has no outline.
fn compact_diamond(red: &impl Fn(i32, i32) -> bool, x: i32, y: i32) -> bool {
    [x - 28, x - 27].into_iter().any(|cx| {
        let stroke = |dx: i32| (-1..=1).any(|d| red(cx + dx, y - 15 + dx.abs() + d));
        stroke(0)
            && !red(cx - 11, y - 12)
            && !red(cx + 11, y - 12)
            && stroke(-5)
            && stroke(5)
            && (stroke(-13) || stroke(13))
    })
}
