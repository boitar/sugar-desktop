//! Read the face inside an independently located portrait pin.
//! The optional index contains local sampled colors, never input coordinates.
use crate::{Pixels, Rect};
use serde::Deserialize;
use std::{collections::BTreeSet, io::Read, path::Path, sync::Arc};
use sugar_core::LogicalPoint;

const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const PATCH: usize = 72;
const RADIUS: i32 = PATCH as i32 / 2;
const SEARCH: i32 = 7;
const MAX_LOSS: f32 = 0.07;
const MIN_MARGIN: f32 = 0.015;
const COARSE_LOSS: f32 = 0.14;

#[derive(Clone, Debug, Default)]
pub(crate) struct CombatPortraits(Arc<[Portrait]>);

#[derive(Debug)]
struct Portrait {
    name: String,
    variants: Vec<Variant>,
}

#[derive(Debug)]
struct Variant {
    points: Vec<(isize, [u8; 3])>,
    ref_energy: f32,
    max_norm: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPortrait {
    name: String,
    variants: Vec<RawVariant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVariant {
    width: i32,
    height: i32,
    points: Vec<[u8; 5]>,
}

impl CombatPortraits {
    pub(crate) fn load(directory: Option<&Path>) -> Self {
        let Some(file) =
            directory.and_then(|dir| std::fs::File::open(dir.join("combat-portraits.json")).ok())
        else {
            return Self::default();
        };
        let mut bytes = Vec::new();
        if !matches!(file.take(FILE_LIMIT + 1).read_to_end(&mut bytes), Ok(n) if n as u64 <= FILE_LIMIT)
        {
            return Self::default();
        }
        Self::parse(&bytes).unwrap_or_default()
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let rows = serde_json::from_slice::<Vec<RawPortrait>>(bytes).ok()?;
        if !(2..=96).contains(&rows.len()) {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut portraits = Vec::with_capacity(rows.len());
        for RawPortrait { name, variants } in rows {
            if name.is_empty()
                || name.len() > 96
                || name.trim() != name
                || name.chars().any(char::is_control)
                || !names.insert(name.clone())
                || !(1..=16).contains(&variants.len())
            {
                return None;
            }
            let variants = variants
                .into_iter()
                .map(Variant::compile)
                .collect::<Option<Vec<_>>>()?;
            portraits.push(Portrait { name, variants });
        }
        Some(Self(portraits.into()))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn identify(&self, pixels: Pixels<'_>, marker: LogicalPoint) -> Option<&str> {
        if self.is_empty() {
            return None;
        }
        let [x, y] = marker.0.map(i32::from);
        let crop = pixels.crop(Rect {
            x: x - RADIUS,
            y: y - RADIUS,
            w: PATCH as i32,
            h: PATCH as i32,
        })?;
        let mut data = [[0; 3]; PATCH * PATCH];
        for (i, pixel) in data.iter_mut().enumerate() {
            *pixel = crop.rgb((i % PATCH) as i32, (i / PATCH) as i32);
        }
        let mut best = (f32::INFINITY, "");
        let mut second = f32::INFINITY;
        for portrait in &*self.0 {
            let loss = portrait
                .variants
                .iter()
                .map(|variant| variant.find(&data))
                .fold(f32::INFINITY, f32::min);
            if loss < best.0 {
                second = best.0;
                best = (loss, &portrait.name);
            } else {
                second = second.min(loss);
            }
        }
        (best.0 <= MAX_LOSS && second - best.0 >= MIN_MARGIN).then_some(best.1)
    }
}

impl Variant {
    fn compile(row: RawVariant) -> Option<Self> {
        let RawVariant {
            width,
            height,
            points,
        } = row;
        if !(15..=53).contains(&width)
            || !(19..=53).contains(&height)
            || !(12..=160).contains(&points.len())
        {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut ref_energy = 0_u32;
        let mut checked = Vec::with_capacity(points.len());
        for [x, y, r, g, b] in points {
            let (x, y) = (i32::from(x), i32::from(y));
            if x >= width || y >= height || !seen.insert((x, y)) {
                return None;
            }
            let dx = x - width / 2;
            let dy = y - height / 2;
            let offset = dy as isize * PATCH as isize + dx as isize;
            let color = [r, g, b];
            let energy: u32 = color.into_iter().map(|v| u32::from(v).pow(2)).sum();
            ref_energy += energy;
            checked.push((energy, offset, color));
        }
        if ref_energy == 0 {
            return None;
        }
        // Brighter samples make an obviously wrong patch hit the loss bound
        // sooner. The final score remains independent of sampling order.
        checked.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
        let points: Vec<_> = checked
            .into_iter()
            .map(|(_, offset, color)| (offset, color))
            .collect();
        let ref_energy = ref_energy as f32;
        let max_norm = (ref_energy * (points.len() * 3 * 255 * 255) as f32).sqrt();
        Some(Self {
            points,
            ref_energy,
            max_norm,
        })
    }

    fn find(&self, data: &[[u8; 3]; PATCH * PATCH]) -> f32 {
        let mut best = (f32::INFINITY, 0, 0);
        // Search a two-pixel grid, then refine around its best translation at
        // unit spacing without expanding the bounded marker neighbourhood.
        for dy in (1 - SEARCH..SEARCH).step_by(2) {
            for dx in (1 - SEARCH..SEARCH).step_by(2) {
                let loss = self.loss(data, dx, dy, COARSE_LOSS);
                if loss < best.0 {
                    best = (loss, dx, dy);
                }
            }
        }
        if !best.0.is_finite() {
            return f32::INFINITY;
        }
        let (mut refined, x, y) = best;
        for dy in (y - 1).max(-SEARCH)..=(y + 1).min(SEARCH) {
            for dx in (x - 1).max(-SEARCH)..=(x + 1).min(SEARCH) {
                refined = refined.min(self.loss(data, dx, dy, MAX_LOSS + MIN_MARGIN));
            }
        }
        refined
    }

    fn loss(&self, data: &[[u8; 3]; PATCH * PATCH], dx: i32, dy: i32, ceiling: f32) -> f32 {
        let centre = (RADIUS + dy) as isize * PATCH as isize + (RADIUS + dx) as isize;
        let bound = (self.max_norm * ceiling).ceil() as u32;
        let (mut errors, mut energy) = (0_u32, 0_u32);
        for &(offset, reference) in &self.points {
            let sample = data[(centre + offset) as usize];
            for (a, b) in sample.into_iter().zip(reference) {
                errors += i32::from(a).abs_diff(i32::from(b)).pow(2);
                energy += u32::from(a).pow(2);
            }
            if errors > bound {
                return f32::INFINITY;
            }
        }
        if energy == 0 {
            return f32::INFINITY;
        }
        errors as f32 / (energy as f32 * self.ref_energy).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RgbaFrame, Rotation};
    use serde_json::json;

    #[test]
    #[ignore = "requires original mainland battle frames and the locally built portrait index"]
    fn private_portrait_replay_rejects_wrong_names_and_non_portrait_slots() {
        use std::time::Instant;
        let corpus = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
        let model = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_PORTRAITS").unwrap());
        let portraits = CombatPortraits::load(Some(&model));
        assert!(!portraits.is_empty());
        let s5 = "checks/evidence/20261122-s5-reliable-completion/国服";
        let samples = [
            (
                "basic",
                "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png".into(),
                &[(271, 515, "米卡"), (861, 500, "海德玛丽")][..],
                &[(422, 495), (566, 494)][..],
            ),
            (
                "five",
                format!("{s5}/1795400467-58de1bfe/操作后/004692-003935.png"),
                &[(419, 499, "布蕾兹贝尔"), (566, 491, "罗丝薇瑟")],
                &[(272, 510), (715, 492), (862, 500)],
            ),
            (
                "before",
                format!("{s5}/1795411413-c796bc9e/操作后/005203-001585.png"),
                &[
                    (272, 514, "罗丝薇瑟"),
                    (419, 496, "布蕾兹贝尔"),
                    (714, 490, "阿拉贝拉"),
                ],
                &[(566, 492)],
            ),
            (
                "after",
                format!("{s5}/1795411413-c796bc9e/操作后/005204-001611.png"),
                &[
                    (291, 509, "罗丝薇瑟"),
                    (472, 493, "布蕾兹贝尔"),
                    (653, 487, "阿拉贝拉"),
                ],
                &[(838, 490)],
            ),
            (
                "four",
                format!("{s5}/1795402569-1d3f8d61/操作后/004738-000435.png"),
                &[
                    (263, 519, "罗丝薇瑟"),
                    (387, 501, "布蕾兹贝尔"),
                    (631, 488, "阿拉贝拉"),
                ],
                &[(512, 490)],
            ),
            (
                "three",
                format!("{s5}/1795419521-495626ea/操作后/005687-004946.png"),
                &[(386, 502, "布蕾兹贝尔"), (632, 488, "罗丝薇瑟")],
                &[(272, 500), (767, 488)],
            ),
        ];
        let mut accepted = 0;
        let mut count = 0;
        let mut badge_latency = Vec::new();
        let mut hand_latency = Vec::new();
        let mut geom_count = 0;
        let mut geom_accepted = 0;
        for (name, file, positives, negatives) in samples {
            let image = image::open(corpus.join(file)).unwrap().into_rgba8();
            let frame = RgbaFrame::new(image.into_raw()).unwrap();
            let pixels = frame.view(Rotation::Normal, None);
            for &(x, y, expected) in positives {
                count += 1;
                let found = portraits.identify(pixels, LogicalPoint::new(x, y));
                eprintln!("{name} [{x}, {y}] expected={expected} found={found:?}");
                assert!(found.is_none_or(|value| value == expected));
                accepted += usize::from(found.is_some());
            }
            for &(x, y) in negatives {
                let found = portraits.identify(pixels, LogicalPoint::new(x, y));
                eprintln!("{name} [{x}, {y}] geometric negative found={found:?}");
                assert!(found.is_none());
            }
            let battle = crate::battle_evidence::read(pixels, false);
            for marker in battle.owner_markers.into_iter().flatten() {
                geom_count += 1;
                let [x, y] = marker.0;
                let expected = positives.iter().find_map(|&(px, py, expected)| {
                    (x.abs_diff(px) <= 7 && y.abs_diff(py) <= 7).then_some(expected)
                });
                assert!(expected.is_some(), "{name} unexpected marker {marker:?}");
                let found = portraits.identify(pixels, marker);
                eprintln!("{name} marker={marker:?} expected={expected:?} found={found:?}");
                assert!(found.is_none() || found == expected);
                geom_accepted += usize::from(found.is_some());
            }
            for _ in 0..20 {
                let start = Instant::now();
                let battle = crate::battle_evidence::read(pixels, false);
                for marker in battle.owner_markers.into_iter().flatten() {
                    let badge_start = Instant::now();
                    std::hint::black_box(portraits.identify(pixels, marker));
                    badge_latency.push(badge_start.elapsed().as_micros());
                }
                hand_latency.push(start.elapsed().as_micros());
            }
        }
        badge_latency.sort_unstable();
        hand_latency.sort_unstable();
        let percentile = |data: &[u128], p: usize| data[(data.len() * p / 100).min(data.len() - 1)];
        eprintln!(
            "portrait={accepted}/{count} markers={geom_accepted}/{geom_count} badgeP50/P95={}/{} us handP50/P95={}/{} us",
            percentile(&badge_latency, 50),
            percentile(&badge_latency, 95),
            percentile(&hand_latency, 50),
            percentile(&hand_latency, 95),
        );
        assert!(geom_count >= 14);
        assert!(geom_accepted >= 6);
    }

    #[test]
    fn rejects_missing_bad_and_ambiguous_templates() {
        assert!(CombatPortraits::default().is_empty());
        assert!(CombatPortraits::parse(b"[{}]").is_none());
        let marker = LogicalPoint::new(420, 500);
        let mut points = Vec::new();
        let mut rgba = vec![0_u8; 1280 * 720 * 4];
        for i in 0..15 {
            let (x, y) = (i % 5 * 2 + 8, i / 5 * 2 + 10);
            points.push([x as u8, y as u8, 235, 149, 95]);
            let at = ((500 + y - 12) * 1280 + 420 + x - 12) * 4;
            rgba[at..at + 3].copy_from_slice(&[235, 149, 95]);
        }
        let patch = RgbaFrame::new(rgba).unwrap();
        let view = patch.view(Rotation::Normal, None);
        let row = |name, points| json!({"name":name,"variants":[{"width":24,"height":24,"points":points}]});
        let distinct = points
            .iter()
            .map(|p| [p[0], p[1], 33, 220, 178])
            .collect::<Vec<_>>();
        let bytes = json!([row("角色甲", &points), row("角色乙", &distinct)]).to_string();
        let good = CombatPortraits::parse(bytes.as_bytes()).unwrap();
        assert_eq!(good.identify(view, marker), Some("角色甲"));
        assert_eq!(good.identify(view, LogicalPoint::new(900, 500)), None);
        let bytes = json!([row("角色甲", &points), row("角色乙", &points)]).to_string();
        let tied = CombatPortraits::parse(bytes.as_bytes()).unwrap();
        assert_eq!(tied.identify(view, marker), None);
    }
}
