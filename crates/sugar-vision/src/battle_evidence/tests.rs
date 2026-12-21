use super::{CombatView, controls, enemies, point, read};
use crate::{FRAME_BYTES, RgbaFrame, Rotation};

fn paint(bytes: &mut [u8], x: usize, y: usize, rgb: [u8; 3]) {
    let at = (y * 1280 + x) * 4;
    bytes[at..at + 3].copy_from_slice(&rgb);
}

fn toolbar(bytes: Vec<u8>) -> CombatView {
    let frame = RgbaFrame::new(bytes).unwrap();
    let pixels = frame.view(Rotation::Normal, None);
    // Even a credible toolbar in isolation cannot enable in-game input.
    assert_eq!(read(pixels, false), CombatView::default());
    let mut result = CombatView::default();
    controls::toolbar(pixels, &mut result);
    result
}

#[test]
fn off_requires_two_white_swords_with_hilts_and_a_menu() {
    const WHITE: [u8; 3] = [245; 3];
    let mut raw = vec![0; FRAME_BYTES];
    for y in 25..=50 {
        for x in 1215..1245 {
            if matches!(y,24..=26|36..=38|49..=51) {
                paint(&mut raw, x, y, WHITE);
            }
        }
    }
    assert_eq!(toolbar(raw.clone()).auto, None);
    // A narrow X or a downscaled icon must not be read as crossed swords.
    for size in [4, 8] {
        for delta in -size..=size {
            for width in -1..=1 {
                for sign in [-1, 1] {
                    paint(
                        &mut raw,
                        (1063 + width + sign * delta) as usize,
                        (37 + delta) as usize,
                        WHITE,
                    );
                }
            }
        }
        assert_eq!(toolbar(raw.clone()).auto, None);
    }
    for y in 41..=46 {
        for x in [1063 - (49 - y), 1063 + (49 - y)] {
            paint(&mut raw, x, y, WHITE);
        }
    }
    let off = toolbar(raw.clone());
    assert_eq!(
        (off.auto, off.auto_point),
        (Some(false), Some(point(1063, 38)))
    );
    paint(&mut raw, 1067, 45, [242, 211, 154]);
    assert_eq!(
        toolbar(raw.clone()).auto,
        None,
        "mixed active/inactive frame"
    );
    paint(&mut raw, 1067, 45, WHITE);
    paint(&mut raw, 1225, 37, [0; 3]);
    assert_eq!(toolbar(raw).auto, None, "menu hidden");
}

#[test]
fn no_controls_or_targets_on_solid_colour_or_a_lone_hp_stripe() {
    for value in [0, 120, 215, 255] {
        let frame = RgbaFrame::new(vec![value; FRAME_BYTES]).unwrap();
        let pixels = frame.view(Rotation::Normal, None);
        assert_eq!(read(pixels, false), CombatView::default());
        assert_eq!(read(pixels, true), CombatView::default());
        assert_eq!(controls::end_turn(pixels), None);
    }
    let mut raw = vec![0; FRAME_BYTES];
    for x in 800..935 {
        for y in 190..196 {
            paint(&mut raw, x, y, [248, 85, 127]);
        }
    }
    let frame = RgbaFrame::new(raw).unwrap();
    let mut view = CombatView::default();
    enemies(frame.view(Rotation::Normal, None), &mut view);
    assert_eq!(view, CombatView::default());
    let mut flash = frame.bytes().to_vec();
    for y in 160..198 {
        for x in 754..799 {
            paint(&mut flash, x, y, [204, 52, 111]);
        }
    }
    let frame = RgbaFrame::new(flash).unwrap();
    enemies(frame.view(Rotation::Normal, None), &mut view);
    assert_eq!(
        view,
        CombatView::default(),
        "a solid attack flash beside a real stripe has no diamond edges"
    );
}

fn paint_rect(bytes: &mut [u8], xs: std::ops::RangeInclusive<usize>, ys: std::ops::RangeInclusive<usize>, rgb: [u8; 3]) {
    for y in ys {
        for x in xs.clone() {
            paint(bytes, x, y, rgb);
        }
    }
}

/// Paint the leading `0` and `/` of `0X/10` so `hand_count` accepts the counter.
fn paint_hand_counter_shell(raw: &mut [u8]) {
    const INK: [u8; 3] = [235; 3];
    for &(x, y) in &[
        (630, 694),
        (626, 697),
        (636, 698),
        (626, 704),
        (636, 703),
        (630, 707),
        (662, 694),
        (658, 706),
    ] {
        paint(raw, x, y, INK);
    }
}

/// Paint a 1080p->720p / Global zh-TW ones digit for `0X/10`:
/// top bar y=694..=695, mid bar y=700..=701, bottom bar y=707..=708 (so y=706 is dark),
/// upper-right open gap of `6` at y=698 (with a hook down to y=697).
fn paint_tw_hand_digit(raw: &mut [u8], digit: u8) {
    const INK: [u8; 3] = [235; 3];
    // Top bar
    paint_rect(raw, 642..=652, 694..=695, INK);
    // Bottom bar at y=707..=708 (leaves y=706 dark, exercising the fallback grid)
    paint_rect(raw, 642..=652, 707..=708, INK);
    if matches!(digit, 5 | 6 | 8) {
        paint_rect(raw, 642..=652, 700..=701, INK);
    }
    // Upper-left bar
    paint_rect(raw, 641..=643, 695..=700, INK);
    // Upper-right bar (for 6, paint a top-right hook at y=696..=697 leaving y=698 open)
    if matches!(digit, 0 | 8) {
        paint_rect(raw, 651..=653, 695..=700, INK);
    } else if digit == 6 {
        paint_rect(raw, 651..=653, 695..=697, INK);
    }
    // Lower-left bar (for 5, leave y=703 open)
    if matches!(digit, 0 | 6 | 8) {
        paint_rect(raw, 641..=643, 701..=707, INK);
    }
    // Lower-right bar
    paint_rect(raw, 651..=653, 701..=707, INK);
}

#[test]
fn tw_scaled_hand_count_reads_bottom_y707_digits_and_unlocks_toolbar() {
    const WHITE: [u8; 3] = [245; 3];
    const GOLD: [u8; 3] = [242, 211, 154];

    for digit in [0_u8, 5, 6, 8] {
        let mut raw = vec![0; FRAME_BYTES];
        paint_hand_counter_shell(&mut raw);
        paint_tw_hand_digit(&mut raw, digit);
        // Paint menu hamburger + active golden auto swords at x=1063 so toolbar() runs.
        for y in [25, 37, 50] {
            paint(&mut raw, 1225, y, WHITE);
        }
        for &(dx, y) in &[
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
        ] {
            paint(&mut raw, (1063 + dx) as usize, y as usize, GOLD);
        }

        let frame = RgbaFrame::new(raw).unwrap();
        let view = read(frame.view(Rotation::Normal, None), false);
        assert_eq!(view.hand_count, Some(digit), "tw digit {digit}");
        assert_eq!(view.auto, Some(true), "toolbar gated on hand_count for {digit}");
        assert_eq!(view.auto_point, Some(point(1063, 38)));
    }
}

#[test]
fn tw_scaled_ap_three_with_y665_upper_left_serif_is_not_misread_as_nine() {
    const BRIGHT: [u8; 3] = [255; 3];
    const GRAY: [u8; 3] = [170; 3];

    let build_ap = |connect_left_to_mid: bool| {
        let mut raw = vec![0; FRAME_BYTES];
        paint_hand_counter_shell(&mut raw);
        paint_tw_hand_digit(&mut raw, 5);
        // Top, middle, bottom bars of AP 3/9 (y=655..=687)
        paint_rect(&mut raw, 628..=652, 656..=659, BRIGHT);
        paint_rect(&mut raw, 634..=652, 668..=673, BRIGHT);
        paint_rect(&mut raw, 628..=652, 682..=686, BRIGHT);
        // Right vertical bars (upper & lower)
        paint_rect(&mut raw, 648..=652, 659..=682, BRIGHT);
        // Upper-left serif down to y=665 (leaving y=666..=667 open for `3`,
        // or continuing through y=668 for `9`).
        let upper_left_bottom = if connect_left_to_mid { 670 } else { 665 };
        paint_rect(&mut raw, 628..=632, 659..=upper_left_bottom, BRIGHT);
        let frame = RgbaFrame::new(raw).unwrap();
        read(frame.view(Rotation::Normal, None), false).ap
    };

    assert_eq!(build_ap(false), Some(3));
    assert_eq!(build_ap(true), Some(9));

    // Gray AP 0 keeps continuous vertical bars through y=665..=666.
    let mut raw = vec![0; FRAME_BYTES];
    paint_hand_counter_shell(&mut raw);
    paint_tw_hand_digit(&mut raw, 0);
    paint_rect(&mut raw, 628..=652, 655..=658, GRAY);
    paint_rect(&mut raw, 628..=652, 682..=685, GRAY);
    paint_rect(&mut raw, 628..=632, 658..=682, GRAY);
    paint_rect(&mut raw, 648..=652, 658..=682, GRAY);
    let frame = RgbaFrame::new(raw).unwrap();
    assert_eq!(read(frame.view(Rotation::Normal, None), false).ap, Some(0));
}

#[test]
fn tw_hand_count_reads_one_and_seven_and_neutral_gray_zero_ap_over_warm_art() {
    const INK: [u8; 3] = [235; 3];
    // 01/10 (vertical stroke at x=647..=648, y=694..=708, empty flanks x=641 & x=654)
    let mut one_raw = vec![0; FRAME_BYTES];
    paint_hand_counter_shell(&mut one_raw);
    paint_rect(&mut one_raw, 647..=648, 694..=708, INK);
    paint(&mut one_raw, 645, 696, INK);
    let frame_one = RgbaFrame::new(one_raw).unwrap();
    assert_eq!(
        read(frame_one.view(Rotation::Normal, None), false).hand_count,
        Some(1)
    );

    // 07/10 (top bar + upper-right diagonal descending through (647,701) to (645,706))
    let mut seven_raw = vec![0; FRAME_BYTES];
    paint_hand_counter_shell(&mut seven_raw);
    paint_rect(&mut seven_raw, 642..=652, 694..=695, INK);
    paint_rect(&mut seven_raw, 649..=651, 696..=698, INK);
    paint_rect(&mut seven_raw, 646..=648, 699..=702, INK);
    paint_rect(&mut seven_raw, 644..=646, 703..=708, INK);
    let frame_seven = RgbaFrame::new(seven_raw).unwrap();
    assert_eq!(
        read(frame_seven.view(Rotation::Normal, None), false).hand_count,
        Some(7)
    );

    // Neutral-gray AP 0 (175,175,175) surrounded by warm bright pink card art (220,170,180)
    // where plain min>=165 fills the hollow center, so only the low-chroma zero_ink pass reads 0.
    let mut zero_raw = vec![0; FRAME_BYTES];
    paint_hand_counter_shell(&mut zero_raw);
    paint_tw_hand_digit(&mut zero_raw, 5);
    paint_rect(&mut zero_raw, 620..=660, 648..=690, [220, 170, 180]);
    const NEUTRAL_ZERO: [u8; 3] = [175, 175, 175];
    paint_rect(&mut zero_raw, 628..=652, 655..=658, NEUTRAL_ZERO);
    paint_rect(&mut zero_raw, 628..=652, 682..=685, NEUTRAL_ZERO);
    paint_rect(&mut zero_raw, 628..=632, 658..=682, NEUTRAL_ZERO);
    paint_rect(&mut zero_raw, 648..=652, 658..=682, NEUTRAL_ZERO);
    let frame_zero = RgbaFrame::new(zero_raw).unwrap();
    assert_eq!(
        read(frame_zero.view(Rotation::Normal, None), false).ap,
        Some(0)
    );
}

#[test]
fn filled_keyhole_padlock_sets_manual_lock_and_reads_speed() {
    const WHITE: [u8; 3] = [245; 3];
    const GOLD: [u8; 3] = [242, 211, 154];
    let mut raw = vec![0; FRAME_BYTES];
    // Menu hamburger
    for y in [25, 37, 50] {
        paint(&mut raw, 1225, y, WHITE);
    }
    // Filled keyhole padlock centered at (1063, 38)
    let (cx, cy) = (1063_usize, 38_usize);
    paint_rect(&mut raw, cx - 5..=cx + 5, cy - 1..=cy + 8, [220, 220, 220]);
    paint_rect(&mut raw, cx - 1..=cx + 1, cy + 2..=cy + 5, [70, 70, 70]); // dark keyhole
    paint_rect(&mut raw, cx - 4..=cx + 4, cy - 9..=cy - 8, [200, 200, 200]); // top shackle
    paint_rect(&mut raw, cx - 4..=cx - 3, cy - 8..=cy - 1, [200, 200, 200]);
    paint_rect(&mut raw, cx + 3..=cx + 4, cy - 8..=cy - 1, [200, 200, 200]);
    // Outer ring segments
    paint_rect(&mut raw, cx - 2..=cx + 2, cy - 18..=cy - 16, [210, 210, 210]);
    paint_rect(&mut raw, cx - 2..=cx + 2, cy + 16..=cy + 18, [210, 210, 210]);
    paint_rect(&mut raw, cx - 18..=cx - 16, cy..=cy + 4, [210, 210, 210]);
    paint_rect(&mut raw, cx + 16..=cx + 18, cy - 5..=cy - 2, [210, 210, 210]);
    // Active gold speed arrows at x=1146
    for &(dx, y) in &[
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
    ] {
        paint(&mut raw, (1146 + dx) as usize, y as usize, GOLD);
    }
    let view = toolbar(raw);
    assert!(view.manual_lock);
    assert_eq!(view.speed, Some(true));
    assert_eq!(view.speed_point, Some(point(1146, 38)));
}

#[test]
fn boss_stunned_closely_spaced_and_ultra_low_hp_enemies_are_detected() {
    const RED: [u8; 3] = [240, 60, 120];
    const BOSS_PINK: [u8; 3] = [245, 50, 140];
    const EMPTY: [u8; 3] = [66, 68, 72];
    const WHITE: [u8; 3] = [230, 230, 230];
    const WARM_SKY: [u8; 3] = [68, 52, 34];

    // 1. Boss hot-pink stripe + solid bright-pink countdown diamond at x=700, y=150.
    let mut boss_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut boss_raw, 700..=860, 150..=156, BOSS_PINK);
    let (bcx, bcy) = (700 - 32, 150 + 9);
    for dy in -26_i32..=26 {
        let span = 28 - dy.abs();
        paint_rect(
            &mut boss_raw,
            (bcx - span) as usize..=(bcx + span) as usize,
            (bcy + dy) as usize..=(bcy + dy) as usize,
            RED,
        );
    }
    let mut boss_view = CombatView::default();
    enemies(
        RgbaFrame::new(boss_raw).unwrap().view(Rotation::Normal, None),
        &mut boss_view,
    );
    assert_eq!(boss_view.enemies[0], Some(point(800, 350)));

    // 2. Two closely spaced (~115px apart) stunned enemies over warm golden-brown desert sky.
    let mut stunned_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut stunned_raw, 500..=1200, 100..=260, WARM_SKY);
    for ex in [720_usize, 835] {
        paint_rect(&mut stunned_raw, ex..=ex + 90, 180..=184, [248, 85, 127]);
        let (sx, sy) = (ex - 25, 180 + 6);
        for d in -4_i32..=4 {
            paint(&mut stunned_raw, (sx as i32 + d) as usize, (sy as i32 + d) as usize, WHITE);
            paint(&mut stunned_raw, (sx as i32 + d) as usize, (sy as i32 - d) as usize, WHITE);
        }
    }
    let mut stunned_view = CombatView::default();
    enemies(
        RgbaFrame::new(stunned_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        &mut stunned_view,
    );
    assert_eq!(stunned_view.enemies[0], Some(point(720 + 67, 361)));
    assert_eq!(stunned_view.enemies[1], Some(point(835 + 67, 361)));

    // 3. Ultra-low-HP (<2%) enemy with empty gray track + stunned X diamond at x=813, y=135.
    let mut empty_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut empty_raw, 813..=940, 135..=138, EMPTY);
    let (sx, sy) = (813 - 25, 135 + 6);
    for d in -4_i32..=4 {
        paint(&mut empty_raw, (sx as i32 + d) as usize, (sy as i32 + d) as usize, WHITE);
        paint(&mut empty_raw, (sx as i32 + d) as usize, (sy as i32 - d) as usize, WHITE);
    }
    let mut empty_view = CombatView::default();
    enemies(
        RgbaFrame::new(empty_raw).unwrap().view(Rotation::Normal, None),
        &mut empty_view,
    );
    assert_eq!(empty_view.enemies[0], Some(point(813 + 67, 317)));

    // 4. Low-HP shielded enemy: slanted narrow pink fill (~12 px) + 2px white
    // damage cap (landing on x+17 at y+3) + steel-blue shielded empty track
    // (~RGB(42, 68, 122)) + standard red countdown diamond.
    let mut shielded_raw = vec![0; FRAME_BYTES];
    for (dy, shift) in [(0_usize, 0_usize), (1, 1), (2, 1), (3, 4), (4, 4)] {
        let y = 257 + dy;
        paint_rect(&mut shielded_raw, 814 + shift..=825 + shift, y..=y, [255, 86, 138]);
        paint_rect(&mut shielded_raw, 826 + shift..=827 + shift, y..=y, WHITE);
        paint_rect(&mut shielded_raw, 828 + shift..=940, y..=y, [42, 68, 122]);
    }
    // Standard red countdown diamond at (814 - 24, 257 + 7) = (790, 264)
    for (dx, dy) in [(0_i32, -21), (-12, -9), (12, -9)] {
        paint_rect(
            &mut shielded_raw,
            (790 + dx - 1) as usize..=(790 + dx + 1) as usize,
            (264 + dy) as usize..=(264 + dy + 2) as usize,
            [232, 37, 122],
        );
    }
    let mut shielded_view = CombatView::default();
    enemies(
        RgbaFrame::new(shielded_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        &mut shielded_view,
    );
    assert_eq!(shielded_view.enemies[0], Some(point(814 + 67, 404)));

    // 5. Top-anchored shielded Boss at x=714, y=34: cyan shield border at y=33/41,
    // darkened magenta bar RGB(181..193, 31..37, 102..114) at y=34..40, and large
    // countdown diamond centered at (681, 42) whose top apex dips to RGB(151, 39, 113).
    let mut shielded_boss_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut shielded_boss_raw, 714..=920, 33..=33, [0, 119, 165]);
    paint_rect(&mut shielded_boss_raw, 714..=920, 34..=40, [185, 33, 105]);
    paint_rect(&mut shielded_boss_raw, 714..=920, 41..=41, [0, 144, 194]);
    paint_rect(&mut shielded_boss_raw, 680..=682, 18..=19, [151, 39, 113]);
    paint_rect(&mut shielded_boss_raw, 680..=682, 66..=67, [240, 68, 131]);
    paint_rect(&mut shielded_boss_raw, 651..=653, 41..=43, [197, 51, 121]);
    paint_rect(&mut shielded_boss_raw, 709..=711, 41..=43, [197, 50, 119]);
    let mut shielded_boss_view = CombatView::default();
    enemies(
        RgbaFrame::new(shielded_boss_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        &mut shielded_boss_view,
    );
    assert_eq!(shielded_boss_view.enemies[0], Some(point(714 + 100, 317)));
}

#[test]
fn glowing_power_discounted_green_zero_and_breakdown_status_cards_are_detected() {
    use sugar_core::combat::CardKind;
    // 2-card hand: slot 0 at expected (560, 558), slot 1 at expected (720, 558).
    let mut raw = vec![0; FRAME_BYTES];
    paint_hand_counter_shell(&mut raw);
    // Paint `2` for 02/10 hand count (top, upper-right, mid, lower-left, bottom bars).
    const INK: [u8; 3] = [235; 3];
    paint_rect(&mut raw, 642..=652, 694..=695, INK);
    paint_rect(&mut raw, 651..=653, 695..=700, INK);
    paint_rect(&mut raw, 642..=652, 700..=701, INK);
    paint_rect(&mut raw, 641..=643, 701..=707, INK);
    paint_rect(&mut raw, 642..=652, 707..=708, INK);
    // Non-zero AP 3
    paint_rect(&mut raw, 628..=652, 656..=659, [255; 3]);
    paint_rect(&mut raw, 634..=652, 668..=673, [255; 3]);
    paint_rect(&mut raw, 628..=652, 682..=686, [255; 3]);
    paint_rect(&mut raw, 648..=652, 659..=682, [255; 3]);
    // End turn button ring at [1140, 624] so hand scanning runs.
    for dy in -36_i32..=36 {
        for dx in -36_i32..=36 {
            let d2 = dx * dx + dy * dy;
            if (30 * 30..=34 * 34).contains(&d2) {
                paint(&mut raw, (1140 + dx) as usize, (624 + dy) as usize, [180, 225, 255]);
            }
        }
    }
    paint_rect(&mut raw, 1134..=1146, 620..=628, [245; 3]);

    // Slot 0: Golden-haloed Power badge (65, 188, 105) at expected (523, 557) + discounted green `0`.
    paint_rect(&mut raw, 517..=529, 551..=563, [65, 188, 105]);
    paint_rect(&mut raw, 521..=525, 554..=560, [250; 3]);
    // Discounted green `0` centered around (502, 545).
    const LIME: [u8; 3] = [215, 255, 155];
    paint_rect(&mut raw, 494..=510, 535..=538, LIME);
    paint_rect(&mut raw, 494..=510, 552..=555, LIME);
    paint_rect(&mut raw, 494..=497, 538..=552, LIME);
    paint_rect(&mut raw, 507..=510, 538..=552, LIME);

    // Slot 1: Neon-purple Mental Breakdown badge (176, 51, 255) at expected (699, 555).
    paint_rect(&mut raw, 693..=705, 549..=561, [176, 51, 255]);
    paint_rect(&mut raw, 697..=701, 552..=558, [250; 3]);

    // Add minimal card art contrast so identity() != 0.
    paint_rect(&mut raw, 503..=543, 570..=620, [90, 120, 150]);
    paint_rect(&mut raw, 513..=533, 580..=610, [210, 220, 230]);
    paint_rect(&mut raw, 679..=719, 570..=620, [110, 70, 140]);
    paint_rect(&mut raw, 689..=709, 580..=610, [230, 190, 240]);

    let frame = RgbaFrame::new(raw).unwrap();
    let hand = super::cards::hand(frame.view(Rotation::Normal, None), 2);
    let c0 = hand[0].expect("golden-haloed Power card");
    assert_eq!(c0.kind, CardKind::Power);
    assert_eq!(c0.cost, Some(0));
    let c1 = hand[1].expect("raised playable Mental Breakdown card");
    assert_eq!(c1.kind, CardKind::Skill);
    assert_eq!(c1.cost, Some(0));

    // Raised purple card carrying a `⊘` prohibition icon stays unplayable Status.
    let mut raised_prohib_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut raised_prohib_raw, 693..=705, 549..=561, [176, 51, 255]);
    paint_rect(&mut raised_prohib_raw, 697..=701, 552..=558, [250; 3]);
    for &(dx, dy) in &[
        (0_i32, -7_i32),
        (0, 7),
        (-7, 0),
        (7, 0),
        (-3, 3),
        (0, 0),
        (3, -3),
    ] {
        paint_rect(
            &mut raised_prohib_raw,
            (678 + dx - 1) as usize..=(678 + dx + 1) as usize,
            (543 + dy - 1) as usize..=(543 + dy + 1) as usize,
            [170, 170, 170],
        );
    }
    paint_rect(&mut raised_prohib_raw, 679..=719, 570..=620, [110, 70, 140]);
    paint_rect(&mut raised_prohib_raw, 689..=709, 580..=610, [230, 190, 240]);
    let raised_prohib_hand = super::cards::hand(
        RgbaFrame::new(raised_prohib_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        2,
    );
    let raised_prohib = raised_prohib_hand[1].expect("raised ⊘ purple Curse card");
    assert_eq!(raised_prohib.kind, CardKind::Status);
    assert_eq!(raised_prohib.cost, None);

    // Lowered dark-purple Curse (詛咒, e.g. 苦行 RGB(87, 33, 155)) at y + 69 is also Status.
    let mut curse_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut curse_raw, 693..=705, 618..=630, [87, 33, 155]);
    paint_rect(&mut curse_raw, 697..=701, 621..=627, [245; 3]);
    paint_rect(&mut curse_raw, 679..=719, 639..=689, [85, 45, 95]);
    paint_rect(&mut curse_raw, 689..=709, 649..=679, [200, 175, 210]);
    let curse_hand = super::cards::hand(
        RgbaFrame::new(curse_raw).unwrap().view(Rotation::Normal, None),
        2,
    );
    let curse = curse_hand[1].expect("lowered dark-purple Curse Status card");
    assert_eq!(curse.kind, CardKind::Status);
    assert_eq!(curse.cost, None);

    // Lowered prism/gold-foil 2-cost Attack card: fiery coral-orange badge
    // (~RGB(250, 144, 75)) + amber-gold cost digit `2` (~RGB(235, 175, 110)).
    let mut foil_raw = vec![0; FRAME_BYTES];
    // 6-card hand slot 2 expected x=551, y=558 + 69 = 627
    paint_rect(&mut foil_raw, 545..=557, 621..=633, [248, 142, 76]);
    paint_rect(&mut foil_raw, 549..=553, 624..=630, [252, 248, 232]);
    // Amber-gold `2` centered near (532, 616)
    const AMBER: [u8; 3] = [235, 175, 110];
    paint_rect(&mut foil_raw, 526..=538, 608..=610, AMBER);
    paint_rect(&mut foil_raw, 535..=538, 610..=615, AMBER);
    paint_rect(&mut foil_raw, 526..=538, 615..=617, AMBER);
    paint_rect(&mut foil_raw, 526..=529, 617..=623, AMBER);
    paint_rect(&mut foil_raw, 526..=538, 622..=624, AMBER);
    paint_rect(&mut foil_raw, 531..=571, 642..=688, [120, 130, 80]);
    paint_rect(&mut foil_raw, 541..=561, 650..=678, [220, 210, 170]);
    let foil_hand = super::cards::hand(
        RgbaFrame::new(foil_raw).unwrap().view(Rotation::Normal, None),
        6,
    );
    let foil = foil_hand[2].expect("lowered prism/gold-foil 2-cost Attack card");
    assert_eq!(foil.kind, CardKind::Attack);
    assert_eq!(foil.cost, Some(2));

    // Lowered salmon-coral 2-cost foil Attack card (~RGB(190, 107, 95)) in a 5-card hand.
    let mut coral_raw = vec![0; FRAME_BYTES];
    // 5-card hand slot 2 expected x=611, y=558 + 69 = 627
    paint_rect(&mut coral_raw, 606..=618, 624..=636, [245, 110, 79]);
    paint_rect(&mut coral_raw, 610..=614, 627..=633, [252, 250, 245]);
    const CORAL: [u8; 3] = [192, 107, 96];
    paint_rect(&mut coral_raw, 583..=598, 611..=613, CORAL);
    paint_rect(&mut coral_raw, 595..=598, 613..=619, CORAL);
    paint_rect(&mut coral_raw, 583..=598, 619..=621, CORAL);
    paint_rect(&mut coral_raw, 583..=586, 621..=627, CORAL);
    paint_rect(&mut coral_raw, 583..=598, 626..=629, CORAL);
    paint_rect(&mut coral_raw, 591..=631, 645..=690, [110, 95, 70]);
    paint_rect(&mut coral_raw, 601..=621, 653..=680, [200, 180, 155]);
    let coral_hand = super::cards::hand(
        RgbaFrame::new(coral_raw).unwrap().view(Rotation::Normal, None),
        5,
    );
    let coral = coral_hand[2].expect("lowered salmon-coral 2-cost Attack card");
    assert_eq!(coral.kind, CardKind::Attack);
    assert_eq!(coral.cost, Some(2));

    // Lowered debuffed/taxed rose-red 2-cost normal Attack card (~RGB(141, 73, 83))
    // in a 3-card hand (slot 1 expected x=611, y=555+69=624).
    let mut taxed_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut taxed_raw, 604..=616, 619..=631, [154, 37, 52]);
    paint_rect(&mut taxed_raw, 608..=612, 622..=628, [252, 250, 250]);
    const TAX_RED: [u8; 3] = [141, 73, 83];
    paint_rect(&mut taxed_raw, 581..=595, 605..=607, TAX_RED);
    paint_rect(&mut taxed_raw, 592..=595, 607..=613, TAX_RED);
    paint_rect(&mut taxed_raw, 581..=595, 613..=615, TAX_RED);
    paint_rect(&mut taxed_raw, 581..=584, 615..=621, TAX_RED);
    paint_rect(&mut taxed_raw, 581..=595, 621..=624, TAX_RED);
    paint_rect(&mut taxed_raw, 588..=628, 640..=688, [60, 45, 85]);
    paint_rect(&mut taxed_raw, 598..=618, 648..=678, [180, 165, 200]);
    let taxed_hand = super::cards::hand(
        RgbaFrame::new(taxed_raw).unwrap().view(Rotation::Normal, None),
        3,
    );
    let taxed = taxed_hand[1].expect("lowered cost-increased rose-red 2-cost Attack card");
    assert_eq!(taxed.kind, CardKind::Attack);
    assert_eq!(taxed.cost, Some(2));

    // Lit emerald-teal Power (強化) badge (~RGB(76, 178, 180)) + lit cost-increased
    // peach-to-cream `2` inside a red halo (~RGB(255, 100, 65)).
    let mut lit_tax_raw = vec![0; FRAME_BYTES];
    // 6-card hand slot 2 (raised) expected x=551, y=558
    paint_rect(&mut lit_tax_raw, 545..=557, 552..=564, [76, 178, 180]);
    paint_rect(&mut lit_tax_raw, 549..=553, 555..=561, [252, 254, 255]);
    // Red halo behind digit area near (532, 547)
    paint_rect(&mut lit_tax_raw, 524..=541, 537..=557, [255, 100, 65]);
    // Peach-to-cream `2` core
    paint_rect(&mut lit_tax_raw, 526..=538, 539..=541, [255, 180, 133]);
    paint_rect(&mut lit_tax_raw, 535..=538, 541..=547, [255, 224, 160]);
    paint_rect(&mut lit_tax_raw, 526..=538, 546..=548, [255, 240, 170]);
    paint_rect(&mut lit_tax_raw, 526..=529, 548..=554, [255, 250, 180]);
    paint_rect(&mut lit_tax_raw, 526..=538, 553..=555, [255, 255, 195]);
    paint_rect(&mut lit_tax_raw, 531..=571, 572..=620, [95, 70, 115]);
    paint_rect(&mut lit_tax_raw, 541..=561, 580..=610, [215, 200, 230]);
    let lit_tax_hand = super::cards::hand(
        RgbaFrame::new(lit_tax_raw).unwrap().view(Rotation::Normal, None),
        6,
    );
    let lit_tax = lit_tax_hand[2].expect("lit emerald-teal Power card with lit red cost 2");
    assert_eq!(lit_tax.kind, CardKind::Power);
    assert_eq!(lit_tax.cost, Some(2));

    // Lowered unplayable passive Skill card with `⊘` prohibition icon (e.g. Roswita's 劍穗):
    // 10-card hand slot 7 expected x=788, y=558+7+69=634.
    let mut prohib_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut prohib_raw, 784..=796, 627..=639, [29, 86, 156]);
    paint_rect(&mut prohib_raw, 788..=792, 630..=636, [245, 245, 250]);
    // Prohibition circle `⊘` centered at (771, 621) over dark background
    const RING: [u8; 3] = [170, 170, 170];
    for &(dx, dy) in &[
        (0_i32, -7_i32),
        (0, 7),
        (-7, 0),
        (7, 0),
        (-3, 3),
        (0, 0),
        (3, -3),
    ] {
        paint_rect(
            &mut prohib_raw,
            (771 + dx - 1) as usize..=(771 + dx + 1) as usize,
            (621 + dy - 1) as usize..=(621 + dy + 1) as usize,
            RING,
        );
    }
    paint_rect(&mut prohib_raw, 770..=810, 648..=690, [40, 35, 55]);
    paint_rect(&mut prohib_raw, 780..=800, 656..=682, [175, 165, 195]);
    let prohib_hand = super::cards::hand(
        RgbaFrame::new(prohib_raw).unwrap().view(Rotation::Normal, None),
        10,
    );
    let prohib = prohib_hand[7].expect("lowered ⊘ unplayable passive Skill card");
    assert_eq!(prohib.kind, CardKind::Status);
    assert_eq!(prohib.cost, None);
}

#[test]
fn bottom_hand_selection_overlay_detects_hide_pill_and_confirm_state() {
    let mut raw = vec![0; FRAME_BYTES];
    // Top-right `[隱藏 👁]` pill (y=74 & y=116 white border, dark interior, white eye glyph)
    paint_rect(&mut raw, 1134..=1236, 74..=74, [255, 255, 255]);
    paint_rect(&mut raw, 1134..=1236, 116..=116, [255, 255, 255]);
    paint_rect(&mut raw, 1140..=1246, 77..=113, [55, 50, 42]);
    for &(x, y) in &[(1228, 95), (1228, 84), (1228, 106), (1214, 95)] {
        paint_rect(&mut raw, (x - 1)..=(x + 1), (y - 1)..=(y + 1), [228, 228, 228]);
    }
    // Top-left `[全選]` pill (y=74 & y=116 white border, dark interior)
    paint_rect(&mut raw, 36..=140, 74..=74, [255, 255, 255]);
    paint_rect(&mut raw, 36..=140, 116..=116, [255, 255, 255]);
    paint_rect(&mut raw, 45..=135, 77..=113, [55, 50, 42]);
    // Enabled bottom-right `[✓]` circle at (1192, 636): blue glow interior + white checkmark
    paint_rect(&mut raw, 1170..=1220, 616..=660, [29, 59, 97]);
    for &(dx, dy) in &[
        (-14_i32, 0_i32),
        (-10, 4),
        (-6, 8),
        (-1, 13),
        (5, 8),
        (10, 2),
        (16, -4),
        (21, -10),
    ] {
        paint_rect(
            &mut raw,
            (1192 + dx - 1) as usize..=(1192 + dx + 1) as usize,
            (636 + dy - 1) as usize..=(636 + dy + 1) as usize,
            [240, 245, 252],
        );
    }

    let enabled_frame = RgbaFrame::new(raw.clone()).unwrap();
    let enabled_px = enabled_frame.view(Rotation::Normal, None);
    assert!(super::controls::hide_pill(enabled_px));
    assert!(super::controls::select_all_pill(enabled_px));
    let confirm_pt = super::controls::choice_confirm_enabled(enabled_px)
        .expect("glowing blue confirm button should be enabled");
    assert!((i32::from(confirm_pt.0[0]) - 1192).abs() <= 4);
    assert!((i32::from(confirm_pt.0[1]) - 636).abs() <= 4);
    let enabled_view = super::read(enabled_px, true);
    assert_eq!(enabled_view.choice_tap, Some(confirm_pt));
    assert_ne!(enabled_view.signature, 0);

    // Dimmed/disabled confirm circle (neutral gray interior, no blue glow) falls back to `[全選]`
    // when no hand cards are painted.
    paint_rect(&mut raw, 1170..=1220, 616..=660, [52, 54, 56]);
    for &(dx, dy) in &[
        (-14_i32, 0_i32),
        (-10, 4),
        (-6, 8),
        (-1, 13),
        (5, 8),
        (10, 2),
        (16, -4),
        (21, -10),
    ] {
        paint_rect(
            &mut raw,
            (1192 + dx - 1) as usize..=(1192 + dx + 1) as usize,
            (636 + dy - 1) as usize..=(636 + dy + 1) as usize,
            [130, 132, 134],
        );
    }
    let disabled_frame = RgbaFrame::new(raw).unwrap();
    let disabled_px = disabled_frame.view(Rotation::Normal, None);
    assert_eq!(super::controls::choice_confirm_enabled(disabled_px), None);
    assert!(super::controls::choice_confirm_present(disabled_px));
    let disabled_view = super::read(disabled_px, true);
    assert_eq!(
        disabled_view.choice_tap,
        Some(super::LogicalPoint::new(95, 95))
    );
    assert_ne!(disabled_view.signature, 0);
}

#[test]
fn zero_ap_ignores_brighter_neutral_card_art_inside_hollow_center() {
    let mut raw = vec![0; FRAME_BYTES];
    // Flat RGB(170,170,170) strokes of the zero AP numeral at (640, 670)
    paint_rect(&mut raw, 628..=652, 655..=659, [170, 170, 170]);
    paint_rect(&mut raw, 628..=652, 681..=685, [170, 170, 170]);
    paint_rect(&mut raw, 628..=632, 659..=681, [170, 170, 170]);
    paint_rect(&mut raw, 648..=652, 659..=681, [170, 170, 170]);
    // Brighter neutral gray card art showing through (640, 670) inside the hollow center
    paint_rect(&mut raw, 636..=644, 668..=672, [184, 183, 189]);
    let frame = RgbaFrame::new(raw).unwrap();
    assert_eq!(super::counters::actions(frame.view(Rotation::Normal, None)), Some(0));

    // Lowered cyan-foil rose-pink Attack badge (e.g. 光之劍路 ~RGB(187,103,145)) in a 6-card hand:
    // slot 2 expected x=551, y=558+0+69=627.
    let mut foil_atk_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut foil_atk_raw, 548..=560, 622..=631, [187, 103, 145]);
    paint_rect(&mut foil_atk_raw, 552..=556, 625..=629, [240, 240, 245]);
    // Dimmed numeral `1` at (532, 616)
    paint_rect(&mut foil_atk_raw, 529..=535, 608..=610, [175, 175, 178]);
    paint_rect(&mut foil_atk_raw, 532..=535, 608..=624, [175, 175, 178]);
    paint_rect(&mut foil_atk_raw, 533..=573, 645..=690, [40, 120, 155]);
    paint_rect(&mut foil_atk_raw, 543..=563, 653..=680, [190, 225, 240]);
    let foil_hand = super::cards::hand(
        RgbaFrame::new(foil_atk_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        6,
    );
    let foil_atk = foil_hand[2].expect("lowered cyan-foil rose-pink Attack card");
    assert_eq!(foil_atk.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(foil_atk.cost, Some(1));

    // AP = 1 with bright white card-art sparkle sitting at (649, 660) (`u=+7, v=-6`):
    let mut one_glint_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut one_glint_raw, 639..=643, 656..=686, [255, 255, 255]);
    paint_rect(&mut one_glint_raw, 633..=638, 656..=658, [255, 255, 255]);
    paint_rect(&mut one_glint_raw, 648..=655, 654..=666, [255, 255, 255]);
    let one_frame = RgbaFrame::new(one_glint_raw).unwrap();
    assert_eq!(
        super::counters::actions(one_frame.view(Rotation::Normal, None)),
        Some(1)
    );

    // Warm-golden-halo emerald Power badge (e.g. Cassius Pop Eyed P ~RGB(95,141,152)) in 7-card hand:
    // slot 1 expected x=401, y=558+(401-610)^2/4470=567.
    let mut cassius_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut cassius_raw, 402..=412, 566..=575, [95, 141, 152]);
    paint_rect(&mut cassius_raw, 405..=409, 568..=572, [255, 255, 255]);
    paint_rect(&mut cassius_raw, 383..=388, 552..=554, [255, 255, 255]);
    paint_rect(&mut cassius_raw, 386..=388, 552..=570, [255, 255, 255]);
    paint_rect(&mut cassius_raw, 388..=428, 590..=640, [145, 95, 65]);
    paint_rect(&mut cassius_raw, 398..=418, 598..=630, [235, 215, 175]);
    let cassius_hand = super::cards::hand(
        RgbaFrame::new(cassius_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        7,
    );
    let cassius_pwr = cassius_hand[1].expect("warm-halo emerald Power card");
    assert_eq!(cassius_pwr.kind, sugar_core::combat::CardKind::Power);
    assert_eq!(cassius_pwr.cost, Some(1));

    // White-foil-sheen pale rose-pink Attack badge (e.g. 骰子詭計 ~RGB(174,120,151))
    // and white-sheen emerald Power badge (~RGB(115,149,150)) in a 9-card hand:
    // slot 1 expected x=377, y=570; slot 2 expected x=455, y=563.
    let mut sheen_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut sheen_raw, 376..=388, 568..=577, [115, 149, 150]);
    paint_rect(&mut sheen_raw, 380..=384, 570..=574, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 357..=362, 554..=556, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 360..=362, 554..=572, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 362..=402, 592..=640, [145, 95, 65]);
    paint_rect(&mut sheen_raw, 372..=392, 600..=630, [235, 215, 175]);

    paint_rect(&mut sheen_raw, 452..=464, 561..=570, [174, 120, 151]);
    paint_rect(&mut sheen_raw, 456..=460, 563..=567, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 433..=445, 547..=549, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 442..=445, 549..=555, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 433..=445, 554..=556, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 433..=436, 556..=562, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 433..=445, 561..=563, [255, 255, 255]);
    paint_rect(&mut sheen_raw, 438..=478, 585..=635, [90, 45, 70]);
    paint_rect(&mut sheen_raw, 448..=468, 595..=625, [225, 190, 210]);
    let sheen_hand = super::cards::hand(
        RgbaFrame::new(sheen_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        9,
    );
    let sheen_pwr = sheen_hand[1].expect("white-sheen emerald Power card");
    assert_eq!(sheen_pwr.kind, sugar_core::combat::CardKind::Power);
    assert_eq!(sheen_pwr.cost, Some(1));
    let sheen_atk = sheen_hand[2].expect("white-sheen rose-pink Attack card");
    assert_eq!(sheen_atk.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(sheen_atk.cost, Some(2));

    // Tall sparse (2-card hand) lowered cost-increased `2` (21px tall, 16px wide,
    // e.g. 暗黑之刃 at slot 0 expected x=523, y=557+69=626): top bar y=606..608,
    // bottom bar y=624..626 (15px vertical hollow gap needs COST_TALL h=12).
    let mut tall2_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut tall2_raw, 511..=523, 621..=632, [154, 36, 50]);
    paint_rect(&mut tall2_raw, 515..=519, 624..=629, [252, 250, 250]);
    const TALL_RED: [u8; 3] = [141, 73, 83];
    paint_rect(&mut tall2_raw, 488..=501, 606..=608, TALL_RED);
    paint_rect(&mut tall2_raw, 499..=501, 608..=614, TALL_RED);
    paint_rect(&mut tall2_raw, 492..=498, 615..=617, TALL_RED);
    paint_rect(&mut tall2_raw, 487..=489, 619..=624, TALL_RED);
    paint_rect(&mut tall2_raw, 488..=502, 624..=626, TALL_RED);
    paint_rect(&mut tall2_raw, 498..=538, 642..=688, [60, 45, 85]);
    paint_rect(&mut tall2_raw, 508..=528, 650..=678, [180, 165, 200]);
    let tall2_hand = super::cards::hand(
        RgbaFrame::new(tall2_raw).unwrap().view(Rotation::Normal, None),
        2,
    );
    let tall2 = tall2_hand[0].expect("tall sparse lowered 2-cost Attack card");
    assert_eq!(tall2.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(tall2.cost, Some(2));

    // Lowered prism-rose foil `2` (e.g. Dalia 承諾VOW ~RGB(178, 132, 158) over purple
    // card frame ~RGB(131, 65, 196)) in a 2-card hand at slot 1 expected x=699, y=624.
    let mut prism_rose_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut prism_rose_raw, 670..=692, 600..=630, [131, 65, 196]);
    paint_rect(&mut prism_rose_raw, 697..=709, 619..=630, [184, 102, 132]);
    paint_rect(&mut prism_rose_raw, 701..=705, 622..=627, [255, 250, 255]);
    const PRISM_ROSE: [u8; 3] = [178, 132, 158];
    paint_rect(&mut prism_rose_raw, 674..=688, 603..=605, PRISM_ROSE);
    paint_rect(&mut prism_rose_raw, 686..=688, 605..=611, PRISM_ROSE);
    paint_rect(&mut prism_rose_raw, 678..=685, 612..=614, PRISM_ROSE);
    paint_rect(&mut prism_rose_raw, 674..=676, 615..=620, PRISM_ROSE);
    paint_rect(&mut prism_rose_raw, 674..=688, 620..=622, PRISM_ROSE);
    paint_rect(&mut prism_rose_raw, 685..=725, 642..=688, [110, 85, 130]);
    paint_rect(&mut prism_rose_raw, 695..=715, 650..=678, [225, 200, 235]);
    let prism_rose_hand = super::cards::hand(
        RgbaFrame::new(prism_rose_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        2,
    );
    let prism_rose = prism_rose_hand[1].expect("lowered prism-rose foil 2-cost Attack card");
    assert_eq!(prism_rose.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(prism_rose.cost, Some(2));

    // Lowered amber-gold foil `2` over warm pink/tan art (e.g. 掠食者之刃 in 4-card hand
    // slot 1 expected x=523, y=626): strict IncreasedRed rejects pink (161,96,144) and
    // tan (193,155,115) inside the hollow gaps while reading amber (224,160,104).
    let mut amber_bg_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut amber_bg_raw, 490..=500, 608..=616, [161, 96, 144]);
    paint_rect(&mut amber_bg_raw, 500..=510, 616..=622, [193, 155, 115]);
    paint_rect(&mut amber_bg_raw, 515..=527, 621..=632, [216, 101, 64]);
    paint_rect(&mut amber_bg_raw, 519..=523, 624..=629, [255, 255, 250]);
    const AMBER2: [u8; 3] = [224, 160, 104];
    paint_rect(&mut amber_bg_raw, 492..=506, 606..=608, AMBER2);
    paint_rect(&mut amber_bg_raw, 504..=506, 608..=614, AMBER2);
    paint_rect(&mut amber_bg_raw, 496..=502, 615..=617, AMBER2);
    paint_rect(&mut amber_bg_raw, 492..=494, 618..=624, AMBER2);
    paint_rect(&mut amber_bg_raw, 492..=506, 624..=626, AMBER2);
    paint_rect(&mut amber_bg_raw, 500..=540, 642..=688, [120, 70, 75]);
    paint_rect(&mut amber_bg_raw, 510..=530, 650..=678, [225, 165, 130]);
    let amber_bg_hand = super::cards::hand(
        RgbaFrame::new(amber_bg_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        4,
    );
    let amber_bg = amber_bg_hand[1].expect("lowered amber-gold 2 over warm pink/tan art");
    assert_eq!(amber_bg.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(amber_bg.cost, Some(2));

    // Lowered dimmed discounted emerald-green `2` on Status card (e.g. 教母之禮
    // ~RGB(70, 120, 92) at slot 3 of 4-card hand expected x=875, y=555+11+69=635).
    let mut dim_green_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut dim_green_raw, 863..=874, 630..=640, [68, 68, 68]);
    paint_rect(&mut dim_green_raw, 867..=871, 633..=637, [245, 245, 245]);
    const DIM_GREEN: [u8; 3] = [70, 120, 92];
    paint_rect(&mut dim_green_raw, 842..=855, 612..=614, DIM_GREEN);
    paint_rect(&mut dim_green_raw, 853..=856, 614..=620, DIM_GREEN);
    paint_rect(&mut dim_green_raw, 845..=852, 621..=623, DIM_GREEN);
    paint_rect(&mut dim_green_raw, 840..=843, 624..=630, DIM_GREEN);
    paint_rect(&mut dim_green_raw, 840..=854, 630..=632, DIM_GREEN);
    paint_rect(&mut dim_green_raw, 848..=888, 650..=690, [45, 35, 45]);
    paint_rect(&mut dim_green_raw, 858..=878, 658..=682, [175, 165, 175]);
    let dim_green_hand = super::cards::hand(
        RgbaFrame::new(dim_green_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        4,
    );
    let dim_green = dim_green_hand[3].expect("lowered dimmed discounted-green Status card");
    assert_eq!(dim_green.kind, sugar_core::combat::CardKind::Status);
    assert_eq!(dim_green.cost, Some(2));

    // Lowered glowing coral-foil `2` (~RGB(255, 136, 115)) over bright rose-pink foil art
    // (~RGB(230, 114, 121) where g < b, e.g. 掠食者之刃 in a 2-card hand slot 0).
    let mut coral_foil_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut coral_foil_raw, 486..=506, 604..=628, [230, 114, 121]);
    paint_rect(&mut coral_foil_raw, 513..=524, 621..=632, [211, 55, 77]);
    paint_rect(&mut coral_foil_raw, 517..=521, 624..=629, [255, 255, 255]);
    const CORAL_FOIL: [u8; 3] = [255, 136, 115];
    paint_rect(&mut coral_foil_raw, 488..=500, 606..=608, CORAL_FOIL);
    paint_rect(&mut coral_foil_raw, 498..=501, 608..=615, CORAL_FOIL);
    paint_rect(&mut coral_foil_raw, 492..=498, 615..=618, CORAL_FOIL);
    paint_rect(&mut coral_foil_raw, 488..=491, 618..=624, CORAL_FOIL);
    paint_rect(&mut coral_foil_raw, 488..=502, 624..=626, CORAL_FOIL);
    paint_rect(&mut coral_foil_raw, 498..=538, 642..=688, [120, 45, 70]);
    paint_rect(&mut coral_foil_raw, 508..=528, 650..=678, [235, 175, 190]);
    let coral_foil_hand = super::cards::hand(
        RgbaFrame::new(coral_foil_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        2,
    );
    let coral_foil = coral_foil_hand[0].expect("lowered coral-foil 2 over rose-pink art");
    assert_eq!(coral_foil.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(coral_foil.cost, Some(2));

    // Discounted 0-cost lime-green aura (~RGB(120, 220, 82)) beside an Attack badge
    // must NEVER hijack `power_glow` into `CardKind::Power` (e.g. 黑暗斬擊 in 7-card hand slot 1).
    let mut aura_atk_raw = vec![0; FRAME_BYTES];
    // Yellow-lime 0-cost aura immediately left of real Attack badge at (407, 570)
    paint_rect(&mut aura_atk_raw, 386..=400, 556..=576, [120, 220, 82]);
    paint_rect(&mut aura_atk_raw, 388..=395, 560..=570, [255, 255, 200]);
    // Real Attack badge slightly warm-tinted by the aura (~RGB(190, 127, 79)) at (407, 570)
    paint_rect(&mut aura_atk_raw, 402..=412, 565..=575, [190, 127, 79]);
    paint_rect(&mut aura_atk_raw, 405..=409, 568..=572, [255, 255, 255]);
    // Lime-green `0` centered around (388, 558)
    paint_rect(&mut aura_atk_raw, 382..=394, 550..=552, [215, 255, 155]);
    paint_rect(&mut aura_atk_raw, 382..=394, 564..=566, [215, 255, 155]);
    paint_rect(&mut aura_atk_raw, 382..=384, 552..=564, [215, 255, 155]);
    paint_rect(&mut aura_atk_raw, 392..=394, 552..=564, [215, 255, 155]);
    paint_rect(&mut aura_atk_raw, 390..=426, 590..=635, [90, 65, 80]);
    paint_rect(&mut aura_atk_raw, 400..=418, 598..=626, [225, 185, 195]);
    let aura_atk_hand = super::cards::hand(
        RgbaFrame::new(aura_atk_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        7,
    );
    let aura_atk = aura_atk_hand[1].expect("0-cost Attack with bright lime aura");
    assert_eq!(aura_atk.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(aura_atk.cost, Some(0));

    // Raised lit cost-increased `2` (~RGB(255, 188..255, 136..194)) inside a bright
    // pink-peach halo (~RGB(255, 180, 145)) in a 7-card hand slot 2 expected (506, 560).
    let mut lit_halo_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut lit_halo_raw, 480..=500, 542..=562, [255, 180, 145]);
    paint_rect(&mut lit_halo_raw, 503..=515, 557..=567, [210, 62, 74]);
    paint_rect(&mut lit_halo_raw, 507..=511, 560..=564, [255, 255, 255]);
    paint_rect(&mut lit_halo_raw, 484..=494, 544..=546, [255, 187, 136]);
    paint_rect(&mut lit_halo_raw, 492..=495, 546..=552, [255, 224, 158]);
    paint_rect(&mut lit_halo_raw, 486..=492, 552..=554, [255, 250, 175]);
    paint_rect(&mut lit_halo_raw, 484..=486, 554..=560, [255, 255, 185]);
    paint_rect(&mut lit_halo_raw, 484..=496, 559..=561, [255, 255, 194]);
    paint_rect(&mut lit_halo_raw, 490..=528, 582..=630, [110, 55, 65]);
    paint_rect(&mut lit_halo_raw, 500..=520, 592..=620, [235, 175, 165]);
    let lit_halo_hand = super::cards::hand(
        RgbaFrame::new(lit_halo_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        7,
    );
    let lit_halo = lit_halo_hand[2].expect("raised lit cost-increased 2 inside bright peach halo");
    assert_eq!(lit_halo.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(lit_halo.cost, Some(2));

    // Neutral-green Power badge (~RGB(131, 177, 127) e.g. 凱爾肯的使徒) at slot 5 and
    // lit cost-increased `1` whose upper stem starts at peach-orange (~RGB(255, 144, 118)
    // e.g. 飄散的火花) at slot 1 in an 8-card hand (stride 92).
    let mut eight_raw = vec![0; FRAME_BYTES];
    // Slot 5 expected x=749, y=562
    paint_rect(&mut eight_raw, 744..=755, 556..=566, [131, 177, 127]);
    paint_rect(&mut eight_raw, 748..=751, 559..=563, [255, 255, 255]);
    paint_rect(&mut eight_raw, 725..=737, 543..=545, [255, 255, 255]);
    paint_rect(&mut eight_raw, 725..=737, 557..=559, [255, 255, 255]);
    paint_rect(&mut eight_raw, 725..=727, 545..=557, [255, 255, 255]);
    paint_rect(&mut eight_raw, 735..=737, 545..=557, [255, 255, 255]);
    paint_rect(&mut eight_raw, 730..=768, 582..=630, [95, 75, 115]);
    paint_rect(&mut eight_raw, 740..=758, 592..=620, [225, 200, 235]);
    // Slot 1 expected x=381, y=569 (Skill badge + peach-to-cream lit `1`)
    paint_rect(&mut eight_raw, 376..=387, 563..=573, [45, 115, 210]);
    paint_rect(&mut eight_raw, 380..=383, 566..=570, [255, 255, 255]);
    paint_rect(&mut eight_raw, 360..=366, 553..=555, [255, 148, 118]);
    paint_rect(&mut eight_raw, 364..=366, 555..=561, [255, 168, 130]);
    paint_rect(&mut eight_raw, 364..=366, 561..=570, [255, 215, 160]);
    paint_rect(&mut eight_raw, 362..=400, 588..=636, [60, 95, 155]);
    paint_rect(&mut eight_raw, 372..=390, 598..=626, [195, 220, 245]);
    let eight_hand = super::cards::hand(
        RgbaFrame::new(eight_raw).unwrap().view(Rotation::Normal, None),
        8,
    );
    let pwr5 = eight_hand[5].expect("neutral-green 0-cost Power card (凱爾肯的使徒)");
    assert_eq!(pwr5.kind, sugar_core::combat::CardKind::Power);
    assert_eq!(pwr5.cost, Some(0));
    let skl1 = eight_hand[1].expect("lit peach-orange 1-cost Skill card (飄散的火花)");
    assert_eq!(skl1.kind, sugar_core::combat::CardKind::Skill);
    assert_eq!(skl1.cost, Some(1));

    // Lowered cyan-glow-tinted pastel rose `3` (~RGB(205, 160, 195) over cyan glow
    // ~RGB(100, 160, 240), e.g. 片鱗：暗 at slot 5 of 6-card hand expected (911, 647)).
    let mut cyan_rose_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut cyan_rose_raw, 878..=904, 620..=642, [100, 160, 240]);
    paint_rect(&mut cyan_rose_raw, 907..=917, 637..=647, [175, 65, 85]);
    paint_rect(&mut cyan_rose_raw, 910..=914, 640..=644, [245, 220, 230]);
    const CYAN_ROSE: [u8; 3] = [205, 160, 195];
    paint_rect(&mut cyan_rose_raw, 888..=900, 622..=624, CYAN_ROSE);
    paint_rect(&mut cyan_rose_raw, 898..=900, 624..=638, CYAN_ROSE);
    paint_rect(&mut cyan_rose_raw, 891..=899, 628..=630, CYAN_ROSE);
    paint_rect(&mut cyan_rose_raw, 888..=900, 636..=638, CYAN_ROSE);
    paint_rect(&mut cyan_rose_raw, 892..=930, 655..=690, [55, 50, 60]);
    paint_rect(&mut cyan_rose_raw, 902..=920, 662..=684, [215, 200, 195]);
    let cyan_rose_hand = super::cards::hand(
        RgbaFrame::new(cyan_rose_raw)
            .unwrap()
            .view(Rotation::Normal, None),
        6,
    );
    let cyan_rose = cyan_rose_hand[5].expect("lowered cyan-tinted rose 3-cost Attack (片鱗：暗)");
    assert_eq!(cyan_rose.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(cyan_rose.cost, Some(3));

    // Lowered Curse (`詛咒`, e.g. 苦行 at slot 2 of a 5-card hand, expected (611, 627)):
    // dark violet `(87, 33, 155)` badge whose thin white skull glyph blends down to
    // ~RGB(165, 137, 201) (only 6 pixels >= 173, 16 pixels >= 130).
    let mut curse_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut curse_raw, 602..=612, 625..=635, [87, 33, 155]);
    paint_rect(&mut curse_raw, 605..=609, 628..=631, [165, 137, 201]);
    paint_rect(&mut curse_raw, 607..=608, 630..=631, [252, 250, 254]);
    paint_rect(&mut curse_raw, 592..=628, 648..=688, [65, 55, 75]);
    paint_rect(&mut curse_raw, 600..=620, 656..=680, [185, 175, 195]);
    let curse_hand = super::cards::hand(
        RgbaFrame::new(curse_raw).unwrap().view(Rotation::Normal, None),
        5,
    );
    let curse = curse_hand[2].expect("lowered dimmed-skull Curse card (苦行)");
    assert_eq!(curse.kind, sugar_core::combat::CardKind::Status);
    assert_eq!(curse.cost, None);

    // Lowered anti-aliased Status (`狀態異常`, e.g. 出血 at slot 2 of a 6-card hand,
    // expected (551, 627)): solid `(68, 68, 68)` square whose right/top subpixel edge
    // blends to `(44, 42, 44)` and carries dimmed cost `1`.
    let mut bleed_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut bleed_raw, 544..=553, 622..=631, [68, 68, 68]);
    paint_rect(&mut bleed_raw, 544..=554, 621..=621, [44, 42, 44]);
    paint_rect(&mut bleed_raw, 554..=554, 622..=631, [44, 42, 44]);
    paint_rect(&mut bleed_raw, 547..=551, 624..=628, [245, 245, 245]);
    paint_rect(&mut bleed_raw, 526..=531, 608..=610, [185, 185, 185]);
    paint_rect(&mut bleed_raw, 529..=531, 610..=624, [185, 185, 185]);
    paint_rect(&mut bleed_raw, 532..=568, 648..=688, [65, 25, 35]);
    paint_rect(&mut bleed_raw, 542..=560, 656..=680, [190, 55, 65]);
    let bleed_hand = super::cards::hand(
        RgbaFrame::new(bleed_raw).unwrap().view(Rotation::Normal, None),
        6,
    );
    let bleed = bleed_hand[2].expect("lowered anti-aliased 1-cost Status card (出血)");
    assert_eq!(bleed.kind, sugar_core::combat::CardKind::Status);
    assert_eq!(bleed.cost, Some(1));

    // Lowered golden-aura `3` (e.g. 片鱗：明 at slot 0 of 4-card hand, expected (347, 642)):
    // bright yellow-orange card border touching the left of the `3` must NEVER close into
    // a fake `0` on the lowered (y + 69) pass — `allow_zero: false` lets `3` win cleanly.
    let mut gold3_raw = vec![0; FRAME_BYTES];
    paint_rect(&mut gold3_raw, 342..=353, 636..=646, [185, 65, 80]);
    paint_rect(&mut gold3_raw, 346..=350, 639..=643, [252, 245, 245]);
    const GOLD_BORDER: [u8; 3] = [246, 184, 65];
    const GOLD_THREE: [u8; 3] = [254, 178, 85];
    paint_rect(&mut gold3_raw, 314..=318, 622..=640, GOLD_BORDER);
    paint_rect(&mut gold3_raw, 319..=332, 622..=624, GOLD_THREE);
    paint_rect(&mut gold3_raw, 330..=332, 624..=640, GOLD_THREE);
    paint_rect(&mut gold3_raw, 322..=331, 630..=632, GOLD_THREE);
    paint_rect(&mut gold3_raw, 319..=332, 638..=640, GOLD_THREE);
    paint_rect(&mut gold3_raw, 326..=366, 656..=690, [95, 70, 35]);
    paint_rect(&mut gold3_raw, 336..=356, 662..=684, [235, 200, 115]);
    let gold3_hand = super::cards::hand(
        RgbaFrame::new(gold3_raw).unwrap().view(Rotation::Normal, None),
        4,
    );
    let gold3 = gold3_hand[0].expect("lowered golden-aura 3-cost Attack (片鱗：明)");
    assert_eq!(gold3.kind, sugar_core::combat::CardKind::Attack);
    assert_eq!(gold3.cost, Some(3));
}
