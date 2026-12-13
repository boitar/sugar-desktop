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

pub(super) fn read(pixels: Pixels<'_>, choice: bool) -> CombatView {
    let mut view = CombatView::default();
    if choice {
        view.choices = cards::choices(pixels);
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
    let shield_color =
        |[r, g, b]: [i32; 3]| r < 31 && (126..=173).contains(&g) && (191..=239).contains(&b);
    let pink = |x, y| pink_color(rgb(pixels, x, y));
    let shield = |x, y| shield_color(rgb(pixels, x, y));
    let mut used = 0;
    // Each eligible stripe has at least 13 pixels. Probe in strides, then
    // refine the left edge. Keep the full y range for raised rear targets.
    let mut probe = 515;
    // Five enemies can push the last stripe to x=1130, a split pair to 1137.
    const LAST_STRIPE: i32 = 1137;
    while probe <= LAST_STRIPE + 7 && used < MAX_ENEMIES {
        // Adjacent samples along the upper border must share a colour.
        for y in 36..=335 {
            let pixel = rgb(pixels, probe, y);
            let is_pink = pink_color(pixel);
            if !is_pink && !shield_color(pixel) {
                continue;
            }
            let mut x = probe;
            let same = |px| if is_pink { pink(px, y) } else { shield(px, y) };
            while x > probe - 7 && same(x - 1) {
                x -= 1;
            }
            if !(515..=LAST_STRIPE).contains(&x) {
                continue;
            }
            let stripe = if is_pink {
                !pink(x - 1, y)
                    && !pink(x + 5, y - 1)
                    && pink(x + 12, y)
                    && pink(x + 12, y + 4)
                    && !pink(x + 12, y + 6)
            } else {
                !shield(x - 1, y) && shield(x + 12, y) && shield(x + 20, y)
            };
            if !stripe {
                continue;
            }
            let red = |px, py| {
                let [r, g, b] = rgb(pixels, px, py);
                r >= 155 && g <= 92 && b >= 70 && r >= g + 105
            };
            let diamond =
                |dx: i32, dy: i32| (0..=5).any(|offset| red(x - 24 + dx, y + 7 + dy + offset));
            // A wide hit banner can cross one scan line above a genuine
            // diamond. Reject a solid flash only if both lines are red.
            let solid = [-20, -12]
                .into_iter()
                .all(|dy| red(x - 36, y + dy) && red(x - 12, y + dy));
            let standard = !solid
                && (-7..=8).any(|offset| {
                    diamond(0, -21 + offset)
                        && diamond(-12, -9 + offset)
                        && diamond(12, -9 + offset)
                });
            if !standard && !compact_diamond(&red, x, y) {
                continue;
            }
            // High, compact enemies can be airborne. Their centre is above
            // the normal minimum; aiming at y=317 can fall below the body.
            let top = if standard { 317 } else { 259 };
            view.enemies[used] = Some(point(x + 67, (y + 181).clamp(top, 404)));
            view.enemy_counts[used] = counters::countdown(pixels, x - 26, y + 8);
            view.enemy_vitals[used] = enemy_status::read(pixels, x, y, is_pink);
            used += 1;
            probe = x + 118;
            break;
        }
        probe += 8;
    }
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
