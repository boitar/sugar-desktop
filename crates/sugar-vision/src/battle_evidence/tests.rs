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
