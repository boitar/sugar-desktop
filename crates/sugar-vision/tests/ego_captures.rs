//! Public synthetic regressions plus opt-in offline original frame replay.
//! SUGAR_EGO_CORPUS points to the local observation directory.
//! SUGAR_BATTLE_CORPUS points to the historical capture root, if available.
use image::{Rgba, RgbaImage};
use std::path::Path;
use sugar_core::{LogicalPoint, combat::EgoEvidence};
use sugar_vision::{Rect, RgbaFrame, Rotation, ego_evidence::read};

fn draw(image: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) {
    for j in y..y + h {
        for i in x..x + w {
            image.put_pixel(i, j, Rgba([rgb[0], rgb[1], rgb[2], 255]));
        }
    }
}

// A deliberately plain mock HUD with three whole EP, a blue three-cost
// skill, a dim six-cost skill and no third slot. No actual art or glyphs.
fn hud() -> RgbaImage {
    let mut image = RgbaImage::new(1280, 720);
    let white = [255; 3];
    let cyan = [192, 250, 255];
    let dark = [30, 50, 80];
    for (x, y, w, h) in [
        (33, 500, 2, 10),
        (34, 500, 5, 1),
        (34, 504, 5, 1),
        (34, 509, 5, 1),
        (41, 499, 2, 10),
        (42, 504, 4, 1),
        (42, 499, 4, 1),
        (35, 514, 11, 3),
        (35, 517, 2, 5),
        (44, 516, 2, 17),
        (39, 523, 5, 2),
        (35, 533, 11, 2),
    ] {
        draw(&mut image, x, y, w, h, white);
    }
    for x in 22..57 {
        draw(&mut image, x, 548 - (x - 22) / 6, 1, 2, white);
    }
    for y in [555, 575, 595] {
        draw(&mut image, 22, y, 35, 12, cyan);
    }
    for (y, colour) in [(516, cyan), (581, [205; 3])] {
        draw(&mut image, 70, y - 12, 23, 23, colour);
        for bar in [y - 8, y - 2, y + 4] {
            draw(&mut image, 78, bar, 7, 2, dark);
        }
        draw(&mut image, 78, y - 7, 2, 5, dark);
        draw(&mut image, 84, y - 1, 2, 6, dark);
    }
    draw(&mut image, 84, 508, 2, 6, dark);
    draw(&mut image, 78, 579, 2, 6, dark);
    for x in 96..170 {
        draw(
            &mut image,
            x,
            500 - (x - 96) * 13 / 83,
            1,
            3,
            [40, 150, 245],
        );
    }
    image
}

fn observe(raw: RgbaImage) -> EgoEvidence {
    let frame = RgbaFrame::new(raw.into_raw()).unwrap();
    read(frame.view(Rotation::Normal, None))
}

#[test]
fn ready_requires_consistent_energy_fee_and_button_glow() {
    let result = observe(hud());
    assert_eq!(result.ep, Some(3));
    assert_eq!(result.slots.map(|s| s.cost), [Some(3), Some(6), None]);
    assert_eq!(
        result.slots.map(|s| s.ready),
        [Some(true), Some(false), None]
    );
    assert_eq!(
        result.slots.map(|s| s.point),
        [Some(LogicalPoint::new(126, 525)), None, None]
    );
    let mut partial = hud();
    draw(&mut partial, 43, 595, 12, 12, [105, 147, 205]);
    assert_eq!(observe(partial), EgoEvidence::default());
    let mut transition = hud();
    draw(&mut transition, 96, 487, 80, 20, [0; 3]);
    assert_eq!(observe(transition).slots[0].point, None);
    let mut unpriced = hud();
    draw(&mut unpriced, 70, 504, 22, 23, [192, 250, 255]);
    assert_eq!(observe(unpriced).slots[0].point, None);
    let mut expensive = hud();
    draw(&mut expensive, 84, 508, 2, 6, [192, 250, 255]);
    draw(&mut expensive, 78, 514, 2, 6, [30, 50, 80]);
    assert_eq!(observe(expensive).slots[0].point, None);
}

#[test]
fn rotated_or_obscured_controls_do_not_supply_false_points() {
    let frame = RgbaFrame::new(hud().into_raw()).unwrap();
    let result = read(frame.view(Rotation::Normal, None));
    assert_eq!(
        read(frame.reversed().view(Rotation::Reversed, None)),
        result
    );
    assert_eq!(
        read(frame.view(Rotation::Reversed, None)),
        EgoEvidence::default()
    );
    let partial = read(frame.view(
        Rotation::Normal,
        Some(Rect {
            x: 118,
            y: 510,
            w: 43,
            h: 22,
        }),
    ));
    assert_eq!(partial.slots[0].point, None);
    assert_eq!(partial.slots[1], result.slots[1]);
    assert_eq!(
        observe(RgbaImage::from_pixel(1280, 720, Rgba([255; 4]))),
        EgoEvidence::default()
    );
}

fn original(root: &Path, file: &str) -> EgoEvidence {
    let raw = image::open(root.join(file)).unwrap().into_rgba8();
    assert_eq!(raw.dimensions(), (1280, 720));
    observe(raw)
}

#[test]
fn historical_skill_rail_frames_when_available() {
    let Some(root) = std::env::var_os("SUGAR_EGO_CORPUS") else {
        return;
    };
    let root = Path::new(&root);
    for (file, ep, costs, enabled) in [
        ("event05-025.png", 0, [6, 3, 4], [false, false, false]),
        ("event01-001.png", 1, [6, 4, 3], [false, false, false]),
        ("batch03-0.png", 2, [6, 4, 3], [false, false, false]),
        ("event06-059.png", 3, [3, 6, 6], [true, false, false]),
        ("event06-060.png", 3, [3, 6, 6], [true, false, false]),
        ("event02-004.png", 3, [3, 6, 3], [true, false, true]),
        ("batch09-0.png", 3, [6, 4, 3], [false, false, true]),
        ("event05-002.png", 4, [4, 3, 6], [true, true, false]),
        ("event08-003.png", 4, [6, 6, 3], [false, false, true]),
        ("batch12-1.png", 5, [6, 4, 6], [false, true, false]),
        ("event07-005.png", 5, [3, 6, 6], [true, false, false]),
        ("batch12-2.png", 6, [6, 4, 6], [true, true, true]),
    ] {
        let result = original(root, file);
        assert_eq!(result.ep, Some(ep), "{file}");
        assert_eq!(result.slots.map(|s| s.cost), costs.map(Some), "{file}");
        assert_eq!(result.slots.map(|s| s.ready), enabled.map(Some), "{file}");
        assert_eq!(result.slots.map(|s| s.point.is_some()), enabled, "{file}");
    }
    // No guessed point during cut-ins, a faded screen or a lit cost chip with the
    // skill rim still dark. These are different from a stable grey control.
    for file in [
        "event05-001.png",
        "event05-024.png",
        "event07-040.png",
        "event07-003.png",
    ] {
        assert!(
            original(root, file).slots.iter().all(|s| s.point.is_none()),
            "{file}"
        );
    }
}

#[test]
fn historical_shifted_rail_and_disabled_cost_when_available() {
    let Some(root) = std::env::var_os("SUGAR_BATTLE_CORPUS") else {
        return;
    };
    let root = Path::new(&root);
    assert_eq!(
        original(
            root,
            "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png"
        ),
        EgoEvidence::default()
    );
    let empty = original(root, "assets/回归样本/战斗/双按钮控制/auto-on-speed-on.png");
    assert!(empty.slots.iter().all(|s| s.point.is_none()));
    let disabled = original(
        root,
        "checks/evidence/20261125-two-round-collection/cn-battle-start-stall-original.png",
    );
    assert_eq!(disabled.ep, Some(2));
    assert_eq!(disabled.slots.map(|s| s.cost), [Some(3), Some(5), Some(6)]);
    assert!(
        disabled
            .slots
            .iter()
            .all(|s| s.ready == Some(false) && s.point.is_none())
    );
}
