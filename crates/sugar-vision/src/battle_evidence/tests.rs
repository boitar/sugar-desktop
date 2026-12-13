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
