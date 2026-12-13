//! Adjacent CN frames: the third card leaves the hand, AP falls from 3 to 2.
//! Only the toolbar is simulated. The enemy hit itself is not documented.
pub const BEFORE: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005203-001585.png";
pub const AFTER: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005204-001611.png";

pub fn manual(image: &mut image::RgbaImage) {
    for y in 18..57 {
        for x in 1043..1084 {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            if r >= 197 && g >= 161 && r.saturating_sub(b) > 27 {
                image.get_pixel_mut(x, y).0[..3].fill(255);
            }
        }
    }
}

// Labelled independently of the planner: 焰息相触 → right-hand enemy.
pub fn expected_drag([x, y]: [u16; 2], [tx, ty]: [u16; 2]) -> bool {
    (594..=618).contains(&x)
        && (570..=620).contains(&y)
        && (1010..=1160).contains(&tx)
        && (330..=465).contains(&ty)
}
