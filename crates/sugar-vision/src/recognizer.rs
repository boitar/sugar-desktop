use crate::{
    Color, ColorOrder, Glyph, GridModels, MaskPoint, OcrProvider, Pixels, Rect, RgbaFrame,
    Rotation, Search,
    auxiliary::{codex_affixes, codex_storage, route_link, route_node, route_reward, route_upper},
    program::{Eval, Program},
    safety::gold_flash,
    similarity,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::{ops::Deref, sync::Arc};
use sugar_assets::Assets;
use sugar_core::CrystalSpend;

#[derive(Clone, Debug, Deserialize, Default)]
pub struct Config {
    #[serde(rename = "采集语言")]
    pub locale: Option<String>,
    #[serde(rename = "赛季专属")]
    pub season: Option<i64>,
    #[serde(rename = "开启模式卡厄思")]
    pub farming_mode: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    #[serde(rename = "pageId")]
    pub page_id: u16,
    pub subtype: Option<u16>,
    pub rotation: Option<u8>,
    pub known: bool,
    pub incomplete: bool,
    pub markers: Map<String, Value>,
}

pub struct Recognition {
    pub frame: Observation,
    pub proof: Option<String>,
    pub missing: BTreeSet<String>,
    pub(crate) crystal_spend: Option<CrystalSpend>,
    pub(crate) title: String,
    pub(crate) sampled_rotation: Rotation,
    entry_offset: [i32; 2],
}

impl Recognition {
    fn page(id: u16, subtype: Option<u16>, pixels: Pixels<'_>, title: &str, proof: &str) -> Self {
        Self {
            frame: Observation {
                page_id: id,
                subtype,
                rotation: None,
                known: true,
                incomplete: false,
                markers: Map::new(),
            },
            proof: (!proof.is_empty()).then(|| proof.to_owned()),
            title: title.to_owned(),
            missing: BTreeSet::new(),
            crystal_spend: None,
            sampled_rotation: pixels.rotation,
            entry_offset: [0, 0],
        }
    }

    fn unknown(pixels: Pixels<'_>, incomplete: bool, proof: &str) -> Self {
        let mut result = Self::page(5, None, pixels, "未知界面", proof);
        result.frame.known = false;
        result.frame.incomplete = incomplete;
        result
    }

    fn mark(mut self, key: &str, val: Value) -> Self {
        self.frame.markers.insert(key.to_owned(), val);
        self
    }

    fn overlay_incomplete(&self) -> bool {
        self.frame.markers.contains_key("overlayIncomplete")
    }

    fn weak_fate(&self) -> bool {
        self.frame.page_id == 25
            && self
                .proof
                .as_ref()
                .is_some_and(|p| p.starts_with("rule-source:"))
    }
}

enum RecognitionAssets<'a> {
    Borrowed(&'a Assets),
    Shared(Arc<Assets>),
}

impl Deref for RecognitionAssets<'_> {
    type Target = Assets;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(assets) => assets,
            Self::Shared(assets) => assets,
        }
    }
}

pub struct Recognizer<'a> {
    assets: RecognitionAssets<'a>,
    exclusion: Option<Rect>,
    program: Program,
    models: GridModels,
    masks: BTreeMap<String, Vec<MaskPoint>>,
    literals: BTreeMap<String, Vec<Vec<i32>>>,
    dice: Option<crate::dice_evidence::DiceDetector>,
    entry: crate::entry_evidence::EntryDetector,
    event_ocr: crate::m3_evidence::EventOcrCatalog,
    item_catalog: crate::item_ocr::ItemCatalog,
    pub(crate) combat_guide: crate::CombatGuide,
    power: Option<crate::power_evidence::PowerDetector>,
}

#[derive(Default)]
pub struct Session {
    pub(crate) rotation: Option<Rotation>,
    weak_fate: Option<(Rotation, u64)>,
    frame_serial: u64,
    rotation_probe: Option<(u16, Option<u16>, Rotation, u64)>,
}

impl Session {
    pub const fn confirmed_rotation(&self) -> Option<Rotation> {
        self.rotation
    }
}

fn mask_points(rows: &[Vec<i32>]) -> Result<Vec<MaskPoint>> {
    rows.iter()
        .map(|row| match row.as_slice() {
            [x, y, on] | [x, y, on, _] => Ok(MaskPoint {
                x: *x,
                y: *y,
                on: *on == 1,
                cut: row.get(3).copied().map(u8::try_from).transpose()?,
            }),
            _ => anyhow::bail!("invalid mask sample"),
        })
        .collect()
}

fn mask_array<const N: usize>(rows: [[i32; 3]; N]) -> [MaskPoint; N] {
    rows.map(|[x, y, on]| MaskPoint {
        x,
        y,
        on: on == 1,
        cut: None,
    })
}

fn rgb_is(pixels: Pixels<'_>, x: i32, y: i32, condition: impl Fn([i16; 3]) -> bool) -> bool {
    pixels
        .absolute(x, y)
        .is_some_and(|rgb| condition(rgb.map(i16::from)))
}

// Interruption prompt: bright 1- or 2-line error strip, hollow arrow and
// underlined "点击屏幕" / "點擊屏幕". The identifier and background vary between errors.
fn interrupt_prompt(pixels: Pixels<'_>) -> bool {
    let light = |x, y| rgb_is(pixels, x, y, |rgb| rgb.into_iter().min().unwrap() >= 156);
    let dark = |x, y| rgb_is(pixels, x, y, |rgb| rgb.into_iter().max().unwrap() < 140);
    let has_text_band = |top: i32, height: i32| {
        (top..top + height)
            .step_by(2)
            .any(|y| (500..780).filter(|&x| dark(x, y)).take(12).count() == 12)
    };
    let two_line_strip = [120, 640, 1160]
        .into_iter()
        .all(|x| light(x, 315) && light(x, 405) && dark(x, 300) && dark(x, 418))
        && [323, 380].into_iter().all(|top| has_text_band(top, 18));
    let tall_one_line_strip = [120, 640, 1160]
        .into_iter()
        .all(|x| light(x, 300) && light(x, 420) && dark(x, 276) && dark(x, 445))
        && has_text_band(344, 30);
    (two_line_strip || tall_one_line_strip)
        && [520, 640, 760].into_iter().all(|x| light(x, 672))
        && (-6..=6).any(|dy| {
            [(630, 614), (649, 614), (640, 620), (640, 633)]
                .into_iter()
                .all(|(x, y)| light(x, y + dy))
                && dark(640, 628 + dy)
                && dark(633, 617 + dy)
        })
        && (0..4).all(|i| (645..662).any(|y| (600 + i * 21..618 + i * 21).any(|x| light(x, y))))
}

fn colors(
    pixels: Pixels<'_>,
    points: impl IntoIterator<Item = [i32; 6]>,
    dx: i32,
    dy: i32,
) -> Option<bool> {
    for [x, y, r, g, b, t] in points {
        let rgb = pixels.absolute(x + dx, y + dy)?;
        if rgb
            .into_iter()
            .map(i32::from)
            .zip([r, g, b])
            .any(|(a, b)| (a - b).abs() > t)
        {
            return Some(false);
        }
    }
    Some(true)
}

pub(crate) fn layout(pixels: Pixels<'_>, points: &[MaskPoint], guard: &[[i32; 6]]) -> bool {
    let Some(first) = points.first() else {
        return false;
    };
    for score in 0_i32..=16 {
        for dx in -8_i32..=8 {
            for dy in -8_i32..=8 {
                if dx.abs() + dy.abs() != score {
                    continue;
                }
                if !rgb_is(pixels, first.x + dx, first.y + dy, |rgb| {
                    (rgb.into_iter().min().unwrap() >= i16::from(first.cut.unwrap_or(205)))
                        == first.on
                }) && pixels.absolute(first.x + dx, first.y + dy).is_some()
                {
                    continue;
                }
                if pixels.mask(points, 205, dx, dy, true)
                    && colors(pixels, guard.iter().copied(), dx, dy) == Some(true)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn rgb_orange([r, g, b]: [i16; 3]) -> bool {
    r > 190 && (75..=190).contains(&g) && b < 100
}

fn array_num(value: &Value, index: usize) -> i32 {
    value[index]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .expect("validated visual asset")
}

fn rect(value: &Value) -> Rect {
    Rect {
        x: array_num(value, 0),
        y: array_num(value, 1),
        w: array_num(value, 2),
        h: array_num(value, 3),
    }
}

impl Recognizer<'static> {
    pub fn from_shared(assets: Arc<Assets>, exclusion: Option<Rect>) -> Result<Self> {
        Self::compile(RecognitionAssets::Shared(assets), exclusion)
    }
}

impl<'a> Recognizer<'a> {
    pub fn with_combat_guide(mut self, guide: crate::CombatGuide) -> Self {
        self.combat_guide = guide;
        self
    }

    pub fn new(assets: &'a Assets, exclusion: Option<Rect>) -> Result<Self> {
        Self::compile(RecognitionAssets::Borrowed(assets), exclusion)
    }

    fn compile(source: RecognitionAssets<'a>, exclusion: Option<Rect>) -> Result<Self> {
        let assets = &*source;
        let models = GridModels::compile(assets.models())?;
        let literals: BTreeMap<String, Vec<Vec<i32>>> =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/patterns.json")))?;
        let mut masks = BTreeMap::new();
        for (name, rows) in &assets.entry().patterns {
            if name == "checkpointFourNodeColors" {
                continue;
            }
            let rows = rows
                .iter()
                .map(|v| serde_json::from_value(v.clone()))
                .collect::<Result<Vec<_>, _>>()?;
            masks.insert(
                name.clone(),
                mask_points(&rows).with_context(|| name.clone())?,
            );
        }
        for (name, rows) in &literals {
            if rows.iter().all(|r| r.len() <= 4) {
                masks.insert(name.clone(), mask_points(rows)?);
            }
        }
        let safety_skip = ["SAFETY_SKIP_CURRENT", "SAFETY_SKIP_LEGACY"].map(|name| {
            masks.get(name).cloned().unwrap_or_default()
        });
        let program = Program::compile(assets.scenes(), 1.0, exclusion, safety_skip)?;
        let dice = crate::dice_evidence::DiceDetector::compile(assets.private()).ok();
        let entry = crate::entry_evidence::EntryDetector::new(assets);
        let item_catalog = crate::item_ocr::ItemCatalog::new(assets);
        let event_ocr = crate::m3_evidence::EventOcrCatalog::new(assets);
        let power = crate::power_evidence::PowerDetector::compile(assets).ok();
        Ok(Self {
            assets: source,
            exclusion,
            program,
            models,
            masks,
            literals,
            dice,
            entry,
            event_ocr,
            item_catalog,
            combat_guide: Default::default(),
            power,
        })
    }

    fn points(&self, name: &str) -> &[MaskPoint] {
        self.masks.get(name).map(Vec::as_slice).unwrap_or_default()
    }

    fn mask(&self, pixels: Pixels<'_>, name: &str, cut: u8, strict: bool) -> bool {
        pixels.mask(self.points(name), cut, 0, 0, strict)
    }

    fn defined_colors(&self, name: &str) -> Vec<[i32; 6]> {
        self.literals
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_slice().try_into().ok())
            .collect()
    }

    pub fn read(
        &self,
        image: &RgbaFrame,
        session: &mut Session,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Recognition {
        self.read_with_rotation_policy(image, session, config, ocr, false)
    }

    /// Keep a confirmed runtime orientation until two consecutive, complete
    /// frames identify the same page from the opposite orientation.
    pub fn read_live(
        &self,
        image: &RgbaFrame,
        session: &mut Session,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Recognition {
        let mut result = self.read_with_rotation_policy(image, session, config, ocr, true);
        // Resolve the action layout after orientation is settled, before
        // extracting the panel text. Keep the original page-rule proof.
        if result.frame.page_id == 20
            && result.frame.subtype == Some(1)
            && result.frame.known
            && !result.frame.incomplete
            && let Some(layout) = self.lifted_event_layout(self.rule_pixels(image, &result))
        {
            result.frame.subtype = Some(layout);
        }
        result
    }

    fn read_with_rotation_policy(
        &self,
        image: &RgbaFrame,
        session: &mut Session,
        config: &Config,
        ocr: &dyn OcrProvider,
        verify_rotation_change: bool,
    ) -> Recognition {
        session.frame_serial += 1;
        let previous_probe = session.rotation_probe.take();
        let original = session.rotation.unwrap_or(Rotation::Normal);
        let detect = |rotation| {
            let pixels = image.view(rotation, self.exclusion);
            if verify_rotation_change {
                if self
                    .dice_detector()
                    .is_some_and(|dice| dice.is_crystal_recharge(pixels))
                {
                    return Recognition::page(
                        39,
                        Some(12),
                        pixels,
                        "时之发条充能",
                        "crystal-recharge-fixed-icons",
                    );
                }
                if crate::dice_evidence::recharge_dialog_visible(pixels) {
                    let crystal = ocr
                        .supports(crate::OcrSite::CrystalDialog)
                        .then(|| crate::crystal_evidence::read(pixels, ocr))
                        .flatten()
                        .and_then(|lines| crate::crystal_evidence::classify(&lines).crystal);
                    let mut result = Recognition::page(
                        39,
                        Some(12),
                        pixels,
                        "时之发条充能",
                        if crystal.is_some() {
                            "crystal-recharge-ocr"
                        } else {
                            "crystal-recharge-fixed-panel"
                        },
                    );
                    result.crystal_spend =
                        Some(if crate::dice_evidence::recharge_cancel_visible(pixels) {
                            crystal.unwrap_or_else(|| {
                                self.dice_detector()
                                    .and_then(|dice| dice.recharge_cancel_point(pixels))
                                    .map_or(CrystalSpend::ConfirmOnly, CrystalSpend::Cancel)
                            })
                        } else {
                            CrystalSpend::ConfirmOnly
                        });
                    return result;
                }
                if Self::extra_reward_disabled(pixels) {
                    return Recognition::page(
                        2,
                        None,
                        pixels,
                        "战利品验证卡领取确认",
                        "extra-reward-disabled",
                    )
                    .mark("extraReward", json!(true))
                    .mark("extraRewardUnavailable", json!(true));
                }
            }
            self.read_direction(pixels, config, ocr)
        };
        let mut result = detect(original);
        if result.overlay_incomplete() {
            return result;
        }
        if session.rotation.is_none() && result.weak_fate() {
            let other = detect(original.other());
            if other.proof.as_deref() == Some("own-entry-foreground")
                && other.frame.markers.get("battleCardChoice") == Some(&Value::Bool(true))
            {
                result = other;
            } else {
                if other.overlay_incomplete() {
                    return other;
                }
                let conflict =
                    other.frame.incomplete || other.frame.known && other.frame.page_id != 1;
                if let Some(unsettled) =
                    self.weak_result(image, session, original, original, conflict)
                {
                    return unsettled;
                }
            }
        }
        if !result.frame.known || result.frame.page_id == 1 {
            let other = detect(original.other());
            if other.frame.known && other.frame.page_id != 1 {
                if verify_rotation_change && session.rotation.is_some() {
                    let complete = result.frame.page_id == 5
                        && !result.frame.incomplete
                        && !other.frame.incomplete
                        && !other.overlay_incomplete()
                        && !other.weak_fate();
                    if !complete {
                        return result;
                    }
                    let candidate = (other.frame.page_id, other.frame.subtype, original.other());
                    let (page, subtype, rotation) = candidate;
                    if previous_probe != Some((page, subtype, rotation, session.frame_serial - 1)) {
                        session.rotation_probe =
                            Some((page, subtype, rotation, session.frame_serial));
                        return result;
                    }
                }
                if session.rotation.is_none()
                    && other.weak_fate()
                    && let Some(unsettled) = self.weak_result(
                        image,
                        session,
                        original.other(),
                        original,
                        result.frame.incomplete,
                    )
                {
                    return unsettled;
                }
                result = other;
            } else if !result.frame.known && other.overlay_incomplete() {
                return other;
            }
        }
        if result.frame.known && result.frame.page_id != 1 {
            result.frame.rotation = Some(result.sampled_rotation.id());
            session.rotation = Some(result.sampled_rotation);
            if matches!(result.frame.page_id, 8 | 9) {
                self.notice(
                    image.view(result.sampled_rotation, self.exclusion),
                    &mut result,
                );
            }
        }
        result
    }

    fn weak_result(
        &self,
        image: &RgbaFrame,
        session: &mut Session,
        found: Rotation,
        original: Rotation,
        conflict: bool,
    ) -> Option<Recognition> {
        if !conflict
            && session.weak_fate.replace((found, session.frame_serial))
                == Some((found, session.frame_serial - 1))
        {
            return None;
        }
        let mut result = Recognition::unknown(
            image.view(original, self.exclusion),
            true,
            if conflict {
                "ambiguous-rotation"
            } else {
                "weak-rotation-pending"
            },
        );
        result.frame.rotation = Some(original.id());
        Some(result)
    }

    pub(crate) fn power_detector(&self) -> Option<&crate::power_evidence::PowerDetector> {
        self.power.as_ref()
    }
    pub(crate) fn opposite_pixels<'b>(
        &self,
        image: &'b RgbaFrame,
        result: &Recognition,
    ) -> Pixels<'b> {
        image.view(result.sampled_rotation.other(), self.exclusion)
    }

    pub(crate) fn entry_detector(&self) -> &crate::entry_evidence::EntryDetector {
        &self.entry
    }

    pub(crate) fn dice_detector(&self) -> Option<&crate::dice_evidence::DiceDetector> {
        self.dice.as_ref()
    }

    pub(crate) fn rule_models(&self) -> &GridModels {
        &self.models
    }

    pub(crate) fn item_reader<'r>(
        &'r self,
        provider: Option<&'r dyn OcrProvider>,
        config: &Config,
    ) -> Option<crate::item_ocr::ItemReader<'r>> {
        crate::item_ocr::ItemReader::new(&self.item_catalog, provider, config.locale.as_deref())
    }

    pub(crate) fn event_ocr_catalog(&self) -> &crate::m3_evidence::EventOcrCatalog {
        &self.event_ocr
    }

    pub(crate) fn rule_assets(&self) -> &Assets {
        &self.assets
    }
    pub(crate) fn rule_pixels<'b>(&self, image: &'b RgbaFrame, result: &Recognition) -> Pixels<'b> {
        image
            .view(result.sampled_rotation, self.exclusion)
            .aligned(result.entry_offset)
    }
    pub(crate) fn rule_eval<'b>(&'b self, pixels: Pixels<'b>, config: &'b Config) -> Eval<'b> {
        Eval::new(pixels, &self.program, &self.models, &self.assets, config)
    }
    pub(crate) fn rule_mask(&self, pixels: Pixels<'_>, name: &str, cut: u8, strict: bool) -> bool {
        self.mask(pixels, name, cut, strict)
    }
    pub(crate) fn rule_mask_at_y(&self, pixels: Pixels<'_>, name: &str, cut: u8, dy: i32) -> bool {
        pixels.mask(self.points(name), cut, 0, dy, true)
    }
    pub(crate) fn rule_checkpoint(&self, pixels: Pixels<'_>, eval: &mut Eval<'_>) -> Option<i32> {
        if pixels
            .crop(Rect {
                x: 96,
                y: 567,
                w: 32,
                h: 64,
            })
            .is_some()
        {
            return eval.probe("判据_检查点进度", &[]);
        }
        let stage = eval.unhidden_checkpoint()?;
        if stage != 0 {
            return Some(stage);
        }
        let points = self
            .assets
            .entry()
            .patterns
            .get("checkpointFourNodeColors")?
            .iter()
            .map(|v| serde_json::from_value::<[i32; 6]>(v.clone()).ok())
            .collect::<Option<Vec<_>>>()?;
        if !colors(pixels, points, 0, 0)? {
            return Some(-1);
        }
        let mut peaks = Vec::new();
        for y in 653..691 {
            let a = pixels.absolute(162, y)?.map(i16::from);
            let b = pixels.absolute(168, y)?.map(i16::from);
            let [r, g, blue] = std::array::from_fn(|i| a[i] - b[i]);
            peaks.push(if blue >= 25 && g >= 15 && blue - r >= 18 {
                blue
            } else {
                0
            });
        }
        let maxima = peaks
            .windows(3)
            .enumerate()
            .filter_map(|(i, w)| (w[1] > w[0] && w[1] >= w[2]).then_some(i))
            .collect::<Vec<_>>();
        Some(
            if maxima.len() >= 5 && maxima.windows(2).all(|r| (4..=6).contains(&(r[1] - r[0]))) {
                1
            } else {
                -1
            },
        )
    }
    pub(crate) fn rule_safety_shop(&self, pixels: Pixels<'_>) -> Option<bool> {
        let spec = &self.assets.private().safety_shop_title;
        let shape = Glyph::sample(pixels, rect(&spec["rect"]), |rgb| {
            let low = rgb.into_iter().min().unwrap();
            low >= 210 && rgb.into_iter().max().unwrap() - low < 35
        })?;
        if shape.ink_count() == 0 {
            return Some(false);
        }
        spec["glyphs"]
            .as_array()?
            .iter()
            .filter_map(Glyph::from_json)
            .any(|glyph| similarity(&shape, &glyph, 0.88, 0.06) >= 0.88)
            .then_some(true)
    }

    /// Only probes edges and node types reachable from the first positively identified origin.
    pub fn route_evidence(
        &self,
        image: &RgbaFrame,
        config: &Config,
        result: &Recognition,
        generation: u64,
    ) -> Option<sugar_core::route_map::MapEvidence> {
        use sha2::{Digest, Sha256};
        use sugar_core::{
            BoardFingerprint,
            route_map::{MapEvidence, MapTile, NodePosition, RouteNode, RouteReward},
        };
        if result.frame.page_id != 17 || !result.frame.known || result.frame.incomplete {
            return None;
        }
        let pixels = image.view(result.sampled_rotation, self.exclusion);
        let mut hash = Sha256::new();
        hash.update([pixels.rotation.id()]);
        hash.update(generation.to_le_bytes());
        let fingerprint = [
            Rect {
                x: 0,
                y: 440,
                w: 470,
                h: 245,
            },
            Rect {
                x: 618,
                y: 164,
                w: 21,
                h: 11,
            },
        ]
        .into_iter()
        .all(|rect| {
            let Some(crop) = pixels.crop(rect) else {
                return false;
            };
            for y in 0..rect.h {
                for x in 0..rect.w {
                    hash.update(crop.rgb(x, y));
                }
            }
            true
        })
        .then(|| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&hash.finalize()[..8]);
            BoardFingerprint(u64::from_le_bytes(bytes))
        });
        let mut eval = Eval::new(pixels, &self.program, &self.models, &self.assets, config);
        let mut evidence = MapEvidence::default();
        evidence.fingerprint = fingerprint;
        evidence.generation = generation;
        evidence.upper = route_upper(pixels).map(|up| up == 1);
        'origin: for col in 1..=4 {
            for row in 1..=5 {
                let point = NodePosition::new(row, col).expect("route dimensions");
                let val = eval
                    .probe(
                        "判据_分路起点",
                        &[i32::from(point.phase()), i32::from(row), i32::from(col)],
                    )
                    .map(|v| v == 1);
                evidence.set_origin(point, val);
                if val == Some(true) {
                    break 'origin;
                }
            }
        }
        let Some(origin) = evidence.origin() else {
            return Some(evidence);
        };
        let phase = i32::from(origin.phase());
        let row = i32::from(origin.row());
        let col = i32::from(origin.column());
        let routes = self.assets.routes();
        for to_row in 1..=5 {
            let to = NodePosition::new(to_row, origin.column() + 1).expect("route dimensions");
            let link =
                route_link(pixels, phase, row, col, i32::from(to_row), col + 1).map(|v| v == 1);
            evidence.graph.set_link(origin, to, link);
            if link == Some(true) {
                let kind = route_node(
                    pixels,
                    routes,
                    config.season,
                    phase,
                    i32::from(to_row),
                    col + 1,
                )
                .and_then(RouteNode::from_value);
                let mut badges = RouteReward::default();
                for badge in route_reward(
                    pixels,
                    routes,
                    config.season,
                    phase,
                    i32::from(to_row),
                    col + 1,
                )
                .into_iter()
                .flatten()
                {
                    match badge.as_str() {
                        "maskBody" => badges.mask_body = true,
                        "maskEngraving" => badges.mask_engraving = true,
                        "equipment" => badges.equipment = true,
                        "engraving" => badges.engraving = true,
                        "lightEngraving" => badges.light_engraving = true,
                        "darkEngraving" => badges.dark_engraving = true,
                        "maskOnly" => badges.mask_only = true,
                        "memory" => badges.memory = true,
                        "desire" => badges.desire = true,
                        _ => {}
                    }
                }
                let tile = kind.map(|kind| MapTile {
                    kind,
                    reward: badges,
                });
                evidence.graph.set_tile(to, tile);
                if let Some(tile) = tile {
                    evidence.set_badge(
                        to,
                        crate::auxiliary::compact_badge(
                            pixels,
                            &self.assets,
                            config.season,
                            phase,
                            to,
                            tile,
                        ),
                    );
                }
            }
        }
        Some(evidence)
    }

    pub fn auxiliary(
        &self,
        image: &RgbaFrame,
        config: &Config,
        result: &Recognition,
    ) -> Map<String, Value> {
        let pixels = image.view(result.sampled_rotation, self.exclusion);
        let mut auxiliary = Map::new();
        match result.frame.page_id {
            68 | 69 => {
                let entry = self.assets.entry();
                auxiliary.insert(
                    "storage".into(),
                    json!(
                        (0..3)
                            .map(|i| codex_storage(pixels, entry, i))
                            .collect::<Vec<_>>()
                    ),
                );
                auxiliary.insert(
                    "affixes".into(),
                    json!(
                        (0..3)
                            .map(|i| codex_affixes(pixels, entry, i))
                            .collect::<Vec<_>>()
                    ),
                );
            }
            31 => {
                auxiliary.insert(
                    "flashOuterBorder".into(),
                    crate::flash::ordinary_evidence(pixels, self.assets.private()),
                );
            }
            17 => {
                let routes = self.assets.routes();
                auxiliary.insert("upperRouteExists".into(), json!(route_upper(pixels)));
                auxiliary.insert(
                    "routeNodes".into(),
                    json!([1, 2, 3].map(|c| {
                        (1..=5)
                            .map(|r| route_node(pixels, routes, config.season, 0, r, c))
                            .collect::<Vec<_>>()
                    })),
                );
                auxiliary.insert(
                    "routeLinks".into(),
                    json!([1, 2, 3, 4, 5].map(|r| {
                        (1..=5)
                            .map(|end| route_link(pixels, 0, r, 1, end, 2))
                            .collect::<Vec<_>>()
                    })),
                );
                auxiliary.insert(
                    "routeRewards".into(),
                    json!([1, 2, 3].map(|c| {
                        (1..=5)
                            .map(|r| route_reward(pixels, routes, config.season, 0, r, c))
                            .collect::<Vec<_>>()
                    })),
                );
            }
            _ => (),
        }
        auxiliary
    }

    fn bottom_confirm(&self, pixels: Pixels<'_>) -> bool {
        self.mask(pixels, "bottomConfirmLive", 190, false)
            && [(490, 655), (790, 655), (490, 680), (790, 680)]
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, rgb_orange))
    }

    fn start(&self, pixels: Pixels<'_>) -> Option<u16> {
        let exit = mask_array([
            [1215, 635, 1],
            [1208, 642, 1],
            [1208, 654, 1],
            [1217, 660, 1],
            [1225, 637, 1],
            [1225, 658, 1],
            [1219, 647, 1],
            [1228, 647, 1],
            [1229, 648, 1],
            [1214, 641, 0],
            [1214, 655, 0],
            [1232, 649, 0],
        ]);
        let logo = mask_array([
            [498, 270, 1],
            [600, 275, 1],
            [600, 330, 1],
            [507, 388, 1],
            [602, 429, 1],
            [625, 449, 1],
            [486, 274, 0],
            [510, 250, 0],
        ]);
        // 1080p->720p nearest-neighbor sampling can land on antialiased white
        // corners (~217) of the bottom-right exit icon while its dark interior stays <= 60.
        let exit_visible = pixels.mask(&exit, 200, 0, 0, true);
        if !exit_visible && !pixels.mask(&logo, 220, 0, 0, true) {
            return None;
        }
        let limits = if exit_visible {
            [(518, 640), (640, 763)]
        } else {
            [(599, 640), (640, 681)]
        };
        for (left, right) in limits {
            let mut visible = 0;
            for y in (566..590).step_by(2) {
                for x in (left..right).step_by(3) {
                    visible += usize::from(rgb_is(pixels, x, y, |rgb| {
                        rgb.into_iter().min().unwrap() >= 220
                    }));
                }
            }
            if visible < 12 {
                return Some(1);
            }
        }
        Some(53)
    }

    fn extra_reward_disabled(pixels: Pixels<'_>) -> bool {
        let disabled = [(700, 490), (900, 490), (700, 532), (900, 532)];
        let cancel_cross = [(269, 503), (285, 503), (269, 519), (285, 519)];
        let emblem = mask_array([
            [640, 158, 1],
            [642, 164, 1],
            [660, 152, 1],
            [620, 162, 0],
            [640, 145, 0],
        ]);
        disabled.into_iter().all(|(x, y)| {
            rgb_is(pixels, x, y, |rgb| {
                let low = *rgb.iter().min().unwrap();
                let high = *rgb.iter().max().unwrap();
                low >= 145 && high <= 225 && high - low <= 15
            })
        }) && rgb_is(pixels, 328, 511, |rgb| rgb.into_iter().all(|v| v < 90))
            && cancel_cross
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, |rgb| rgb.into_iter().all(|v| v >= 200)))
            && pixels.mask(&emblem, 180, 0, 0, true)
            && [(946, 508), (952, 503)]
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, |[r, _, b]| b >= 180 && b - r >= 25))
            && (500..524)
                .step_by(2)
                .flat_map(|y| (999..1012).step_by(2).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    rgb_is(pixels, x, y, |[r, g, b]| {
                        r >= 170 && r - g >= 35 && r - b >= 15 && b >= g
                    })
                })
                .take(8)
                .count()
                == 8
    }

    fn entry_offset(&self, pixels: Pixels<'_>, name: &str, cut: u8) -> Option<[i32; 2]> {
        let points = self.points(name);
        // One translation for the entire title and its panel, never per glyph.
        let offsets = [0, -1, 1, -2, 2];
        offsets.into_iter().find_map(|dx| {
            offsets
                .into_iter()
                .find_map(|dy| pixels.mask(points, cut, dx, dy, false).then_some([dx, dy]))
        })
    }

    fn entry_page(
        &self,
        pixels: Pixels<'_>,
        eval: &mut Eval<'_>,
        ocr: &dyn OcrProvider,
    ) -> Option<Recognition> {
        let m = |name, cut| self.mask(pixels, name, cut, false);
        let strict = |name, cut| self.mask(pixels, name, cut, true);
        let page = |id, s, title| Recognition::page(id, s, pixels, title, "own-entry-foreground");
        let task_header = mask_array([
            [550, 78, 1],
            [560, 80, 1],
            [550, 90, 1],
            [550, 100, 1],
            [556, 101, 0],
            [570, 84, 1],
            [554, 76, 0],
            [1119, 84, 1],
            [1227, 96, 1],
            [1245, 96, 1],
            [1203, 87, 0],
            [1255, 79, 0],
        ]);
        let task = pixels.mask(&task_header, 220, 0, 0, true)
            && [47, 352, 658, 963].iter().all(|&x| {
                rgb_is(pixels, x, 177, |[r, g, b]| {
                    r > 210 && g > 85 && g < 180 && b < 90
                })
            });
        if m("battleCardChoiceLive", 220)
            || m("battleHandChoiceLive", 220)
            || task
            || crate::battle_evidence::is_battle_choice_overlay(pixels)
        {
            return Some(page(19, Some(1), "战斗自主选牌").mark("battleCardChoice", json!(true)));
        }
        if m("cardRemovalPreviewTitleLive", 190) && m("cardRemovalPreviewCancelLive", 190) {
            if m("cardRemovalPreviewRemoveLive", 190) {
                return Some(page(71, Some(1), "移除卡牌详情预览"));
            }
            if m("cardRemovalPreviewSelectLive", 190) {
                return Some(page(71, Some(3), "移除卡牌选择预览"));
            }
        }
        if strict("flashSelectionPreviewLive", 190)
            && rgb_is(pixels, 720, 651, |[r, g, b]| {
                r >= 215 && (95..=160).contains(&g) && b <= 80
            })
        {
            return Some(page(71, Some(2), "闪光卡牌详情预览"));
        }
        if [(665, 650), (965, 650), (665, 690), (965, 690)]
            .into_iter()
            .filter(|&(x, y)| rgb_is(pixels, x, y, rgb_orange))
            .count()
            >= 3
            && layout(
                pixels,
                self.points("COPY_PREVIEW_TITLE_CN"),
                &self.defined_colors("COPY_PREVIEW_BUTTONS"),
            )
        {
            return Some(page(34, Some(2), "复制卡牌确认预览"));
        }
        if m("cardDetailTitleLive", 190)
            && m("cardDetailCloseLive", 190)
            && [(490, 655), (790, 655), (490, 680), (790, 680)]
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, rgb_orange))
        {
            return Some(page(71, None, "卡牌查看详情"));
        }
        if m("communicationRetryLive", 220) {
            return Some(page(3, Some(4), "通讯不稳定重试").mark("networkRetry", json!(true)));
        }
        if let Some(id) = self.start(pixels) {
            return Some(page(
                id,
                None,
                if id == 1 {
                    "游戏封面加载中"
                } else {
                    "进入游戏界面"
                },
            ));
        }
        if strict("extraRewardReceiptLive", 220) {
            return Some(page(9, None, "获得道具提示"));
        }
        let extra_button = [(700, 490), (900, 490), (700, 532), (900, 532)];
        if extra_button
            .into_iter()
            .all(|(x, y)| rgb_is(pixels, x, y, rgb_orange))
            && strict("extraRewardDialogLive", 220)
        {
            return Some(
                page(2, None, "战利品验证卡领取确认")
                    .mark("extraReward", json!(true))
                    .mark("extraRewardUnavailable", json!(false)),
            );
        }
        for (name, title) in [
            ("workshopSuccessLive", "精密加工成功"),
            ("memoryMaterializeLive", "记忆实体化"),
        ] {
            if m(name, 190) && self.bottom_confirm(pixels) {
                return Some(page(64, None, title));
            }
        }
        if m("workshopTitleLive", 190) && m("workshopLeaveLive", 190) {
            return Some(page(62, None, "加工记忆卡牌界面"));
        }
        if m("enemyInfoWeakspotLive", 145) {
            return Some(page(19, None, "战斗中怪物简介"));
        }
        if strict("cardRecipientFreeLive", 220) {
            return Some(page(30, Some(0), "佩戴卡牌界面"));
        }
        let confirm = mask_array([[1123, 660, 1], [1123, 676, 1]]);
        if m("copyCardChoiceLive", 220)
            || m("copyCardChoiceTW", 220)
            || strict("UPDATED_COPY_CHOICE", 220)
            || pixels.mask(&confirm, 205, 0, 0, true)
                && ["UPDATED_COPY_CHOICE", "copyCardChoiceLive", "copyCardChoiceTW"]
                    .into_iter()
                    .any(|name| layout(pixels, self.points(name), &[]))
        {
            return Some(page(34, Some(1), "复制卡牌界面"));
        }
        if (m("memoryChoiceGoldLive", 220)
            // Keep the vertical probes for taller shifts as well as the four diagonals.
            || [(-1, -1), (-1, 1), (1, -1), (1, 1), (0, -2), (0, 2)]
                .into_iter()
                .any(|(dx, dy)| pixels.mask(self.points("memoryChoiceGoldLive"), 220, dx, dy, true)))
            && crate::power_evidence::memory_cost_corners(
                pixels,
                self.points("memoryCardReady"),
                163,
            )
            .into_iter()
            .filter(|&visible| visible)
            .count()
                >= 2
        {
            return Some(page(60, None, "选赠记忆卡牌界面"));
        }
        for (name, id, title, outcome) in [
            ("resultFailure", 40, "探险结果界面", Some("failure")),
            ("resultFailureTW", 40, "探险结果界面", Some("failure")),
            ("resultNormal", 40, "探险结果界面", Some("normal")),
            ("resultNormalBestLive", 40, "探险结果界面", Some("normal")),
            ("resultNormalBestTW", 40, "探险结果界面", Some("normal")),
            ("maskCard", 57, "选赠面具卡牌界面", None),
            ("maskCardTW", 57, "选赠面具卡牌界面", None),
            ("maskCardTWNoPT", 57, "选赠面具卡牌界面", None),
        ] {
            if m(name, 220) {
                if id == 40 && name.ends_with("TW") {
                    // TW result masks have only 14 points (e.g. resultFailureTW sits at
                    // x=331..433, y=500..525 with cut=118) and can false-match bright
                    // card art on card-selection lists like Divine Flash.
                    let card_list_header = [560, 720, 880].into_iter().all(|x| {
                        rgb_is(pixels, x, 24, |[r, g, b]| {
                            r >= 100 && g >= 55 && r >= b.saturating_add(65)
                        })
                    });
                    if card_list_header {
                        continue;
                    }
                    if ocr.available() {
                        let reads_result = |area: Rect| {
                            crate::entry_ocr::lines(pixels, ocr, crate::OcrSite::EntryList, area)
                                .is_some_and(|lines| {
                                    let text: String = lines
                                        .iter()
                                        .map(|line| crate::item_ocr::normalize(&line.text))
                                        .collect();
                                    text.contains("探索")
                                        || text.contains("探险")
                                        || text.contains("结果")
                                        || text.contains("失败")
                                        || text.contains("完成")
                                        || text.contains("结算")
                                })
                        };
                        let confirmed = reads_result(Rect {
                            x: 680,
                            y: 50,
                            w: 570,
                            h: 72,
                        }) || reads_result(Rect {
                            x: 310,
                            y: 490,
                            w: 160,
                            h: 60,
                        }) || (name == "resultNormalBestTW"
                            && crate::entry_ocr::lines(
                                pixels,
                                ocr,
                                crate::OcrSite::EntryList,
                                Rect {
                                    x: 70,
                                    y: 120,
                                    w: 96,
                                    h: 48,
                                },
                            )
                            .is_some_and(|lines| {
                                lines
                                    .iter()
                                    .any(|line| line.text.to_ascii_lowercase().contains("mvp"))
                            })
                            && crate::entry_ocr::lines(
                                pixels,
                                ocr,
                                crate::OcrSite::EntryList,
                                Rect {
                                    x: 700,
                                    y: 120,
                                    w: 540,
                                    h: 170,
                                },
                            )
                            .is_some_and(|lines| {
                                let text: String = lines
                                    .iter()
                                    .map(|line| crate::item_ocr::normalize(&line.text))
                                    .collect();
                                text.contains("探索度")
                                    || text.contains("每周进度")
                                    || text.contains("卡厄思规模")
                            }));
                        if !confirmed {
                            continue;
                        }
                    }
                }
                let frame = page(id, None, title);
                return Some(if let Some(outcome) = outcome {
                    frame.mark("resultOutcome", json!(outcome))
                } else {
                    frame
                });
            }
        }
        if (m("ownerFateNotice", 200) || m("ownerFateNoticeTW", 200))
            && (m("ownerFateClose", 190) || m("ownerFateClose", 120))
        {
            return Some(page(8, None, "获得物主命运提示"));
        }
        for (name, title) in [
            ("pureMemoryNoticeTW", "获得纯白记忆提示"),
            ("explorationUnlockTW", "探索记录解锁提示"),
            ("bestiaryUnlockTW", "图鉴解锁提示"),
            ("difficultyUnlockTW", "征服新难度提示"),
        ] {
            if m(name, 200) {
                return Some(page(8, None, title));
            }
        }
        let team = || page(15, None, "编队界面");
        if m("team", 200) || m("teamTW", 200) {
            return Some(self.team_markers(pixels, eval, team()));
        }
        for (name, id, title, cut) in [
            ("openingFate", 25, "选赠命运界面", 210),
            // The reward layout also contains the ordinary choice title.
            ("rewardChoice", 69, "通关奖励法典界面", 220),
            ("rewardChoiceTW", 69, "通关奖励法典界面", 220),
            ("choice", 68, "获得法典界面", 220),
            ("synthesis", 67, "法典合成界面", 220),
            ("synthesisTW", 67, "法典合成界面", 220),
            ("slot", 14, "零式图简介界面", 220),
            ("slotTW", 14, "零式图简介界面", 220),
        ] {
            if let Some(offset) = self.entry_offset(pixels, name, cut) {
                let mut result = page(id, None, title);
                result.entry_offset = offset;
                return Some(result);
            }
        }
        if m("reset", 220) || m("rewardReset", 220) || m("rewardResetTW", 220) || m("coordinateResetTW", 220) {
            return Some(page(8, None, "法典坐标提示"));
        }
        None
    }

    fn team_markers(
        &self,
        pixels: Pixels<'_>,
        eval: &mut Eval<'_>,
        result: Recognition,
    ) -> Recognition {
        if [1136, 956]
            .into_iter()
            .all(|y| eval.predicate("编队模式图标判据", 686, y, 1.0, 1.0, 1.0) == Some(false))
        {
            let enter = mask_array([
                [1084, 657, 1],
                [1096, 656, 1],
                [1111, 657, 1],
                [1098, 646, 0],
                [1109, 657, 0],
            ]);
            return result.mark("teamModeUnavailable", json!(true)).mark(
                "teamEntryReady",
                json!(pixels.mask(&enter, 220, 0, 0, true)),
            );
        }
        result
    }

    fn clinic(
        &self,
        pixels: Pixels<'_>,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Option<bool> {
        let private = self.assets.private();
        let anchors = private
            .clinic_anchors
            .iter()
            .map(|v| std::array::from_fn(|i| array_num(v, i)))
            .collect::<Vec<[i32; 6]>>();
        match colors(pixels, anchors.iter().copied(), 0, 0) {
            None => {
                return if anchors
                    .iter()
                    .filter(|&&a| colors(pixels, [a], 0, 0) == Some(true))
                    .count()
                    == anchors.len() - 1
                {
                    None
                } else {
                    Some(false)
                };
            }
            Some(false) => return Some(false),
            Some(true) => {}
        }
        let check = |points: &[Value], color: fn([u8; 3]) -> bool| -> Option<bool> {
            let mut mismatch = 0;
            for point in points {
                let [x, y, on] = std::array::from_fn(|i| array_num(point, i));
                mismatch += usize::from(color(pixels.absolute(x, y)?) != (on != 0));
            }
            Some(mismatch <= 2)
        };
        let cn_match = check(&private.clinic_title, |rgb| {
            rgb.into_iter().max().unwrap() < 145
        })? && check(&private.clinic_warning, |[r, g, b]| {
            r > 220 && g < 160 && b < 190
        })?;
        if cn_match {
            return Some(true);
        }
        if !private.clinic_title_t_w.is_empty()
            && !private.clinic_warning_t_w.is_empty()
            && check(&private.clinic_title_t_w, |rgb| {
                rgb.into_iter().max().unwrap() < 145
            })?
            && check(&private.clinic_warning_t_w, |[r, g, b]| {
                r > 220 && g < 160 && b < 190
            })?
        {
            return Some(true);
        }
        // On Global zh-TW (1080p->720p), the 48-point single-pixel TW title/warning masks
        // can exceed mismatch <= 2 even though all 5 modal anchors match cleanly.
        if config.locale.as_deref() == Some("zh-TW") && ocr.available() {
            let read_norm = |area: Rect| -> Option<String> {
                let read_site = |site: crate::OcrSite| -> Option<String> {
                    let lines = crate::entry_ocr::lines(pixels, ocr, site, area)?;
                    let joined: String = lines
                        .iter()
                        .map(|line| crate::item_ocr::normalize(&line.text))
                        .collect();
                    (!joined.is_empty()).then_some(joined)
                };
                read_site(crate::OcrSite::EntryTitle)
                    .or_else(|| read_site(crate::OcrSite::EntryList))
            };
            let title_ok = read_norm(Rect {
                x: 540,
                y: 185,
                w: 200,
                h: 50,
            })
            .is_some_and(|text| text.contains("消除记忆"));
            let warning_ok = title_ok
                && read_norm(Rect {
                    x: 400,
                    y: 330,
                    w: 480,
                    h: 65,
                })
                .is_some_and(|text| {
                    text.contains("损坏资料")
                        || text.contains("无法复原")
                        || text.contains("深层创伤")
                });
            if warning_ok {
                return Some(true);
            }
        }
        Some(false)
    }

    fn caption(&self, pixels: Pixels<'_>, name: &str) -> Option<bool> {
        let private = self.assets.private();
        let (points, y, anchors) = if name == "divine" {
            (&private.divine_caption_points, 95, 400..636)
        } else {
            (&private.conversion_caption_points, 694, 260..261)
        };
        let shade = Color::parse("FFFFFF-303030", ColorOrder::Bgr).expect("valid constant");
        for base in anchors {
            let mut matched = true;
            for point in points {
                let x = point["x"].as_i64()? as i32;
                let dy = point["y"].as_i64()? as i32;
                let expected = point["lit"].as_bool()?;
                let found = pixels.region(
                    y - dy,
                    base + x,
                    Search {
                        dx: 0.0,
                        dy: 0.0,
                        rate: 1.0,
                        precision: 1.0,
                    },
                    &shade,
                )?;
                if found != expected {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some(true);
            }
        }
        Some(false)
    }

    fn story(&self, pixels: Pixels<'_>, eval: &mut Eval<'_>) -> Option<String> {
        const DEFAULT_ARROW: [[i32; 3]; 13] = [
            [1193, 630, 1],
            [1196, 630, 1],
            [1200, 630, 1],
            [1195, 632, 1],
            [1198, 632, 1],
            [1196, 634, 1],
            [1197, 634, 1],
            [1196, 623, 0],
            [1196, 626, 0],
            [1189, 631, 0],
            [1204, 631, 0],
            [1191, 635, 0],
            [1202, 635, 0],
        ];
        const DEFAULT_FOOTER: [[i32; 6]; 10] = [
            [1184, 643, 130, 130, 131, 25],
            [1190, 643, 130, 130, 131, 25],
            [1196, 643, 130, 130, 131, 25],
            [1202, 643, 130, 130, 131, 25],
            [1208, 643, 130, 130, 131, 25],
            [1184, 646, 5, 5, 7, 20],
            [1196, 646, 5, 5, 7, 20],
            [1208, 646, 5, 5, 7, 20],
            [640, 680, 1, 1, 1, 18],
            [1196, 680, 1, 1, 1, 18],
        ];
        let default_arrow = mask_array(DEFAULT_ARROW);
        let arrow = self.points("STORY_CONTINUE_ARROW");
        let arrow = if arrow.is_empty() {
            &default_arrow[..]
        } else {
            arrow
        };
        let mut footer = self.defined_colors("STORY_CONTINUE_FOOTER");
        if footer.is_empty() {
            footer = DEFAULT_FOOTER.to_vec();
        }
        // Keep the footer intact. The arrow above it also bobs independently.
        let (_, dy) = [(0, 0), (0, -1), (0, 1), (-1, 0), (1, 0)]
            .into_iter()
            .find(|&(dx, dy)| colors(pixels, footer.iter().copied(), dx, dy) == Some(true))?;
        if eval.top_season_mark() != Some(1)
            || !(layout(pixels, arrow, &[])
                || [0, -1, 1]
                    .into_iter()
                    .any(|dx| (-8..=8).any(|bob| pixels.mask(arrow, 150, dx, dy + bob, true))))
        {
            return None;
        }
        let crop = pixels.crop(Rect {
            x: 235,
            y: 583,
            w: 778,
            h: 77,
        })?;
        let mut ink = Vec::with_capacity(778 * 77);
        for y in 0..77 {
            for x in 0..778 {
                ink.push(crop.rgb(x, y).into_iter().min().unwrap() >= 170);
            }
        }
        if ink.iter().filter(|v| **v).count() >= 40 {
            let bytes = ink.chunks(8).map(|row| {
                row.iter()
                    .enumerate()
                    .fold(0_u8, |acc, (bit, on)| acc | (u8::from(*on) << (7 - bit)))
            });
            return Some(format!("story-continue:{:08x}", crate::crc32(bytes)));
        }
        let mut columns = [0_u8; 778];
        let mut count = 0;
        for y in 0..77 {
            for x in 0..778 {
                let [r, g, b] = crop.rgb(x, y).map(i16::from);
                if r >= 145 && r >= g.max(b) + 45 {
                    columns[x as usize] += 1;
                    count += 1;
                }
            }
        }
        if count < 40 {
            return None;
        }
        let left = columns.iter().position(|v| *v >= 2)?;
        let right = columns.iter().rposition(|v| *v >= 2)?;
        Some(format!("story-continue:red:{}", (right - left + 1) / 12))
    }

    fn notice(&self, pixels: Pixels<'_>, result: &mut Recognition) {
        let title = &result.title;
        if title == "卡牌闪光结果"
            || title == "通知提示"
                && layout(pixels, self.points("CARD_FLASH_TITLE"), &[])
                && layout(pixels, self.points("CARD_FLASH_CLOSE"), &[])
        {
            result.frame.subtype = None;
            result.proof = Some("card-flash-result".into());
            return;
        }
        let semantic = match title.as_str() {
            "获得物主命运提示" => Some("owner-fate-notice"),
            "探索记录解锁提示" => Some("exploration-unlock-notice"),
            "图鉴解锁提示" => Some("bestiary-unlock-notice"),
            "征服新难度提示" => Some("difficulty-unlock-notice"),
            _ => None,
        };
        let region = if result.frame.page_id == 9 {
            (86, 406, 1194, 430)
        } else if semantic == Some("owner-fate-notice") {
            (540, 402, 746, 496)
        } else if title == "获得道具提示" {
            (320, 280, 960, 500)
        } else if semantic.is_some() || title == "法典坐标提示" {
            (345, 390, 935, 477)
        } else {
            (530, 65, 750, 101)
        };
        let key = format!("notice:{title}:{}", semantic.unwrap_or(""));
        result
            .frame
            .markers
            .insert("noticeType".into(), json!([json!(title), json!(semantic)]));
        result.frame.markers.insert("noticeKey".into(), json!(key));
        let (left, top, right, bottom) = region;
        let mut bits = Vec::new();
        for y in (top..bottom).step_by(3) {
            for x in (left..right).step_by(3) {
                let Some(rgb) = pixels.absolute(x, y) else {
                    return;
                };
                bits.push(if rgb.into_iter().min().unwrap() >= 190 {
                    b'1'
                } else {
                    b'0'
                });
            }
        }
        let mut digits = String::new();
        let pad = (4 - bits.len() % 4) % 4;
        let mut val = 0_u32;
        for (i, b) in bits.iter().enumerate() {
            val = (val << 1) | u32::from(*b == b'1');
            if (i + pad) % 4 == 3 {
                digits.push(char::from_digit(val, 16).unwrap());
                val = 0;
            }
        }
        let content = digits.trim_start_matches('0');
        result.frame.markers.insert(
            "noticeContent".into(),
            json!(if content.is_empty() { "0" } else { content }),
        );
        result.frame.markers.insert(
            "noticeKey".into(),
            json!(format!("{key}:{:08x}", crate::crc32(bits))),
        );
    }

    fn read_direction(
        &self,
        pixels: Pixels<'_>,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Recognition {
        let mut eval = Eval::new(pixels, &self.program, &self.models, &self.assets, config);
        if let Some(page) = self.entry_page(pixels, &mut eval, ocr) {
            return self.dice(pixels, page);
        }
        if colors(
            pixels,
            [
                [20, 561, 156, 154, 255, 18],
                [256, 534, 189, 255, 255, 18],
                [256, 545, 115, 243, 247, 18],
                [244, 570, 132, 255, 255, 18],
            ],
            0,
            0,
        ) == Some(true)
        {
            return Recognition::page(73, Some(3), pixels, "次元隧道地图", "tunnel-signal-panel");
        }
        match self.clinic(pixels, config, ocr) {
            Some(true) => return Recognition::page(65, None, pixels, "金币治疗费用窗口", ""),
            None => {
                return Recognition::unknown(pixels, true, "incomplete-clinic-window")
                    .mark("overlayIncomplete", json!(true));
            }
            _ => {}
        }
        if let Some(frame) = self.safety(pixels, &mut eval, config, ocr) {
            return frame;
        }
        if let Some(frame) = self.s5_boss(pixels, config, ocr) {
            return frame;
        }
        if ocr.supports(crate::OcrSite::ItemTitle)
            && crate::reward_equipment_evidence::gear_engraving_page(
                pixels,
                &self.rule_assets().private().gear_engraving_flow,
            )
        {
            return Recognition::page(
                70,
                None,
                pixels,
                "装备刻印界面",
                "gear-engraving-foreground",
            );
        }
        let (mut incomplete, mut overlay_incomplete) = (false, false);
        for check in &self.program.checks {
            let Some(mut hit) = eval.check(check) else {
                continue;
            };
            let page = check.page_id;
            if hit == Some(true) {
                hit = match page {
                    26 | 27 => {
                        if page == 27
                            && !overlay_incomplete
                            && eval.matches_group("选赠禁忌卡牌界面颜色") == Some(true)
                        {
                            return Recognition::page(
                                56,
                                None,
                                pixels,
                                "选赠禁忌卡牌界面",
                                "taboo-offer-foreground",
                            );
                        }
                        if page == 27
                            && !overlay_incomplete
                            && config.locale.as_deref() == Some("zh-TW")
                            && ocr.available()
                            && let Some(lines) = crate::entry_ocr::lines(
                                pixels,
                                ocr,
                                crate::OcrSite::EntryTitle,
                                Rect {
                                    x: 520,
                                    y: 644,
                                    w: 240,
                                    h: 52,
                                },
                            )
                        {
                            let caption: String = lines
                                .iter()
                                .map(|line| crate::item_ocr::normalize(&line.text))
                                .collect();
                            if caption.contains("选择您的命运")
                                || caption.contains("请选择命运")
                                || caption.contains("选择命运")
                            {
                                return Recognition::page(
                                    25,
                                    None,
                                    pixels,
                                    "选赠命运界面",
                                    "tw-ocr-opening-fate",
                                );
                            }
                        }
                        let markers = mask_array([[850, 663, 1], [1005, 665, 1]]);
                        // A card title can scroll under the single actor marker.
                        // Prefer the full list header and let its own rule pick the subtype.
                        if page == 26
                            && (eval.matches_group("赋予闪光卡牌界面颜色") == Some(true)
                                || eval.matches_group("触发闪光卡牌界面颜色") == Some(true)
                                || pixels.mask(&markers, 205, 0, 0, true)
                                    && layout(pixels, self.points("UPDATED_DIVINE_CARD_LIST"), &[]))
                        {
                            Some(false)
                        } else {
                            eval.matches_group("移除卡牌界面颜色").map(|v| !v)
                        }
                    }
                    34 if check.subtype == Some(1) => Some(
                        self.mask(pixels, "copyCardChoiceLive", 220, false)
                            || self.mask(pixels, "copyCardChoiceTW", 220, false),
                    ),
                    25 | 29 => match eval.probe("判据_神光一闪透镜颜色", &[]) {
                        Some(1) => {
                            if self.caption(pixels, "divine") == Some(true) {
                                Some(false)
                            } else {
                                None
                            }
                        }
                        None => None,
                        _ => Some(true),
                    },
                    31 => self.caption(pixels, "conversion").map(|v| !v),
                    32 => self.caption(pixels, "conversion"),
                    _ => Some(true),
                };
            }
            if hit == Some(true) && !check.fallback {
                if overlay_incomplete {
                    incomplete = true;
                    break;
                }
                let mut frame = Recognition::page(
                    page,
                    check.subtype,
                    pixels,
                    &check.title,
                    &format!("rule-source:{}", check.source_line),
                );
                if page == 4
                    && check.subtype == Some(0)
                    && let Some(story) = self.story(pixels, &mut eval)
                {
                    frame.proof = Some("story-continue-arrow".into());
                    frame = frame.mark("storyContinue", json!(story));
                }
                frame.missing = eval.missing;
                return self.dice(pixels, frame);
            }
            if hit.is_none() {
                incomplete = true;
                overlay_incomplete |= matches!(page, 2 | 3 | 65 | 71);
            }
        }
        if !overlay_incomplete {
            if interrupt_prompt(pixels) {
                return Recognition::page(8, None, pixels, "游戏错误提示", "interrupt-tap");
            }
            if let Some(story) = self.story(pixels, &mut eval) {
                return Recognition::page(4, Some(0), pixels, "剧情全景", "story-continue-arrow")
                    .mark("storyContinue", json!(story));
            }
            if layout(pixels, self.points("CARD_FLASH_TITLE"), &[])
                && layout(pixels, self.points("CARD_FLASH_CLOSE"), &[])
            {
                return Recognition::page(8, None, pixels, "卡牌闪光结果", "card-flash-result");
            }
            if layout(pixels, self.points("TRAINING_REWARD_TITLE_CN"), &[])
                && layout(pixels, self.points("TRAINING_REWARD_SKIP"), &[])
            {
                return Recognition::page(
                    29,
                    None,
                    pixels,
                    "训练卡牌界面",
                    "training-card-reward-chrome",
                );
            }
            if self.mask(pixels, "battleDeckHudLive", 155, false)
                && eval.top_season_mark() == Some(1)
            {
                return Recognition::page(19, None, pixels, "战斗中界面", "battle-deck-hud");
            }
            if let Some(frame) = self.tw_ocr_page_fallback(pixels, &mut eval, config, ocr) {
                return frame;
            }
            if eval.top_season_mark() == Some(1) && crate::m3_evidence::auto_play_off(pixels) {
                return Recognition::page(4, Some(0), pixels, "剧情全景", "story-auto-play-off")
                    .mark("storyContinue", json!("story-auto-play-off"))
                    .mark("storyAutoPlay", json!(true));
            }
        }
        let mut frame = Recognition::unknown(
            pixels,
            incomplete,
            if incomplete {
                "incomplete-predicates"
            } else {
                "no-source-rule-matched"
            },
        );
        frame.missing = eval.missing;
        if overlay_incomplete {
            frame = frame.mark("overlayIncomplete", json!(true));
        }
        frame
    }

    fn tw_ocr_page_fallback(
        &self,
        pixels: Pixels<'_>,
        eval: &mut Eval<'_>,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Option<Recognition> {
        if config.locale.as_deref() != Some("zh-TW") || !ocr.available() {
            return None;
        }
        let read_norm_site = |site: crate::OcrSite, area: Rect| -> Option<String> {
            let lines = crate::entry_ocr::lines(pixels, ocr, site, area)?;
            let joined: String = lines
                .iter()
                .map(|line| crate::item_ocr::normalize(&line.text))
                .collect();
            (!joined.is_empty()).then_some(joined)
        };
        let read_norm = |area: Rect| read_norm_site(crate::OcrSite::EntryTitle, area);
        // Safety area (white "跳過" button before using rest/training/meditation).
        // When Delang Shop is present, the bottom-right hint wraps into two lines
        // ("請選擇1種想要在安全區域使用的功能。\n使用商店並不會消耗次數。"),
        // shifting the first line upward above y=568.
        // Global TW Safe Zone & S6 Dispatch Support Station ("派遣支援所") recognition.
        if eval.top_season_mark() == Some(1)
            && [(1090, 650), (1120, 650), (1090, 684), (1120, 684)]
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, |rgb| rgb.into_iter().min().unwrap() >= 220))
            && let Some(skip_text) = read_norm_site(
                crate::OcrSite::EntryList,
                Rect {
                    x: 1085,
                    y: 644,
                    w: 180,
                    h: 52,
                },
            )
            .or_else(|| {
                read_norm(Rect {
                    x: 1085,
                    y: 644,
                    w: 180,
                    h: 52,
                })
            })
            && (skip_text.contains("跳过") || skip_text.contains("派遣支援"))
            && (read_norm_site(
                crate::OcrSite::EntryList,
                Rect {
                    x: 830,
                    y: 524,
                    w: 440,
                    h: 96,
                },
            )
            .is_some_and(|text| {
                text.contains("安全区域")
                    || text.contains("使用商店")
                    || text.contains("派遣支援")
            })
                || read_norm(Rect {
                    x: 850,
                    y: 568,
                    w: 420,
                    h: 48,
                })
                .is_some_and(|text| {
                    text.contains("安全区域")
                        || text.contains("使用商店")
                        || text.contains("派遣支援")
                })
                || read_norm(Rect {
                    x: 840,
                    y: 526,
                    w: 430,
                    h: 46,
                })
                .is_some_and(|text| {
                    text.contains("安全区域") || text.contains("派遣支援")
                }))
        {
            let is_dispatch = skip_text.contains("派遣支援");
            return Some(
                Recognition::page(21, None, pixels, "安全区界面", "tw-safety-skip-button")
                    .mark("safetyExitReady", json!(false))
                    .mark("safetyDispatchStation", json!(is_dispatch)),
            );
        }
        // Post-rest / post-service S6 Dispatch Support Station ("派遣支援所"):
        // bottom-right pill turns orange ("▷ 派遣支援") and the 2-line hint disappears.
        if eval.top_season_mark() == Some(1)
            && [(1090, 660), (1120, 660), (1090, 684), (1120, 684)]
                .into_iter()
                .all(|(x, y)| rgb_is(pixels, x, y, rgb_orange))
            && read_norm_site(
                crate::OcrSite::EntryList,
                Rect {
                    x: 1085,
                    y: 644,
                    w: 180,
                    h: 52,
                },
            )
            .or_else(|| {
                read_norm(Rect {
                    x: 1085,
                    y: 644,
                    w: 180,
                    h: 52,
                })
            })
            .is_some_and(|text| text.contains("派遣支援"))
        {
            return Some(
                Recognition::page(21, None, pixels, "安全区界面", "tw-safety-dispatch-exit")
                    .mark("safetyExitReady", json!(true))
                    .mark("safetyDispatchStation", json!(true)),
            );
        }
        // Season Activity hub ("銀河系災害").
        if read_norm(Rect {
            x: 94,
            y: 12,
            w: 156,
            h: 44,
        })
        .is_some_and(|text| text.contains("银河系灾害"))
            && crate::entry_ocr::lines(
                pixels,
                ocr,
                crate::OcrSite::EntryList,
                Rect {
                    x: 85,
                    y: 80,
                    w: 260,
                    h: 380,
                },
            )
            .is_some_and(|lines| {
                let panel: String = lines
                    .iter()
                    .map(|line| crate::item_ocr::normalize(&line.text))
                    .collect();
                panel.contains("银河徽章") || panel.contains("卡厄思") || panel.contains("每周进度")
            })
        {
            return Some(Recognition::page(
                54,
                None,
                pixels,
                "赛季活动界面",
                "tw-ocr-season-activity",
            ));
        }
        let header_area = Rect {
            x: 350,
            y: 28,
            w: 580,
            h: 88,
        };
        let right_confirm_orange = [(1090, 660), (1120, 660), (1090, 684), (1120, 684)]
            .into_iter()
            .filter(|&(x, y)| rgb_is(pixels, x, y, rgb_orange))
            .count()
            >= 3;
        // S6 Dispatch Support mission select ("派遣支援" footer title + 3 mission cards + gray/orange confirm).
        let dispatch_footer_area = Rect {
            x: 520,
            y: 640,
            w: 240,
            h: 64,
        };
        if [(60, 650), (120, 650), (60, 684), (120, 684)]
            .into_iter()
            .all(|(x, y)| rgb_is(pixels, x, y, |rgb| rgb.into_iter().min().unwrap() >= 220))
            && read_norm_site(crate::OcrSite::EntryList, dispatch_footer_area)
                .or_else(|| read_norm(dispatch_footer_area))
                .is_some_and(|text| text.contains("派遣支援"))
        {
            return Some(
                Recognition::page(
                    77,
                    Some(3),
                    pixels,
                    "S6 派遣支援",
                    "tw-ocr-s6-dispatch-select",
                )
                .mark("s6GatheringReady", json!(right_confirm_orange)),
            );
        }
        let header = read_norm_site(crate::OcrSite::EntryList, header_area)
            .or_else(|| read_norm(header_area));
        if let Some(ref joined) = header {
            if (joined.contains("料理加入书签") || (joined.contains("料理") && joined.contains("书签")))
                && right_confirm_orange
            {
                return Some(
                    Recognition::page(77, Some(1), pixels, "S6 料理书签", "tw-ocr-s6-dish-bookmark")
                        .mark("s6DishBookmark", json!(true)),
                );
            }
            if joined.contains("采集行动") {
                return Some(
                    Recognition::page(77, Some(2), pixels, "S6 采集行动", "tw-ocr-s6-gathering")
                        .mark("s6GatheringReady", json!(right_confirm_orange)),
                );
            }
            if joined.contains("选择保存材料") || joined.contains("保存材料") {
                return Some(
                    Recognition::page(
                        77,
                        Some(4),
                        pixels,
                        "S6 保存材料",
                        "tw-ocr-s6-save-materials",
                    )
                    .mark("s6SaveMaterialsReady", json!(right_confirm_orange)),
                );
            }
            if joined.contains("请选择功能") && !right_confirm_orange {
                return Some(
                    Recognition::page(
                        77,
                        Some(5),
                        pixels,
                        "S6 选择功能",
                        "tw-ocr-s6-direct-pick",
                    )
                    .mark("s6DirectPick", json!(true)),
                );
            }
            if joined.contains("记忆工坊")
                || (joined.contains("记忆雕琢") && !self.bottom_confirm(pixels))
            {
                return Some(Recognition::page(
                    62,
                    None,
                    pixels,
                    "加工记忆卡牌界面",
                    "tw-ocr-workshop",
                ));
            }
            if (joined.contains("记忆雕琢")
                || joined.contains("雕琢成功")
                || joined.contains("雕琢完成")
                || joined.contains("精密加工成功")
                || joined.contains("纯白记忆")
                || joined.contains("记忆实体化"))
                && self.bottom_confirm(pixels)
            {
                return Some(Recognition::page(
                    64,
                    None,
                    pixels,
                    "记忆加工结果",
                    "tw-ocr-workshop-result",
                ));
            }
            if joined.contains("选择刻印的记忆") {
                return Some(Recognition::page(
                    60,
                    None,
                    pixels,
                    "选赠记忆卡牌界面",
                    "tw-ocr-memory-offer",
                ));
            }
            if joined.contains("记忆加工") && !self.bottom_confirm(pixels) {
                return Some(Recognition::page(
                    63,
                    None,
                    pixels,
                    "变更记忆卡牌界面",
                    "tw-ocr-memory-replacement",
                ));
            }
            if (joined.contains("选择誓约") || joined.contains("获得誓约"))
                && !self.bottom_confirm(pixels)
            {
                return Some(Recognition::page(
                    61,
                    None,
                    pixels,
                    "选择誓约界面",
                    "tw-ocr-promise-offer",
                ));
            }
            if joined.contains("卡牌详情") {
                return Some(Recognition::page(
                    71,
                    None,
                    pixels,
                    "卡牌查看详情",
                    "tw-ocr-card-detail",
                ));
            }
            if joined.contains("复制卡牌")
                || (joined.contains("复制") && joined.contains("卡牌"))
            {
                if [(665, 650), (965, 650), (665, 690), (965, 690)]
                    .into_iter()
                    .filter(|&(x, y)| rgb_is(pixels, x, y, rgb_orange))
                    .count()
                    >= 3
                {
                    return Some(Recognition::page(
                        34,
                        Some(2),
                        pixels,
                        "复制卡牌确认预览",
                        "tw-ocr-copy-preview",
                    ));
                }
                // TW boss/reward copy card choice ("請選擇欲複製的卡牌。") always shows
                // the white bottom-right Skip button; guard with it so completion notices
                // mentioning "複製卡牌" never alias here.
                let skip_button = mask_array([[1123, 660, 1], [1123, 676, 1]]);
                if joined.contains("复制卡牌") || pixels.mask(&skip_button, 205, 0, 0, true) {
                    return Some(Recognition::page(
                        34,
                        Some(1),
                        pixels,
                        "复制卡牌界面",
                        "tw-ocr-copy-choice",
                    ));
                }
            }
            if joined.contains("获得法典") {
                return Some(Recognition::page(
                    68,
                    None,
                    pixels,
                    "获得法典界面",
                    "tw-ocr-codex-choice",
                ));
            }
        }
        // Global TW full-screen notice overlays ("點擊畫面可關閉視窗。" / S6 "獲得道具").
        // Widen horizontally to x=420..1020 so right-aligned S6 "完成任務" banners also match.
        let notice_bottom_area = Rect {
            x: 420,
            y: 635,
            w: 600,
            h: 70,
        };
        let notice_loot_area = Rect {
            x: 480,
            y: 175,
            w: 320,
            h: 95,
        };
        let is_loot_notice = read_norm_site(crate::OcrSite::EntryList, notice_loot_area)
            .or_else(|| read_norm(notice_loot_area))
            .is_some_and(|text| text.contains("获得道具"));
        if is_loot_notice
            || read_norm_site(crate::OcrSite::EntryList, notice_bottom_area)
                .or_else(|| read_norm(notice_bottom_area))
                .is_some_and(|text| {
                    text.contains("点击画面可关闭")
                        || text.contains("点击画面即可关闭")
                        || text.contains("点击画面关闭")
                        || text.contains("点击空白")
                })
        {
            if is_loot_notice {
                return Some(Recognition::page(
                    8,
                    None,
                    pixels,
                    "获得道具提示",
                    "tw-ocr-notice-close",
                ));
            }
            let title = header.as_deref().unwrap_or("");
            if title.contains("纯白记忆") {
                return Some(Recognition::page(
                    8,
                    Some(0),
                    pixels,
                    "获得纯白记忆提示",
                    "tw-ocr-pure-memory-notice",
                ));
            }
            if title.contains("灵光一闪") {
                return Some(Recognition::page(
                    8,
                    None,
                    pixels,
                    "卡牌闪光结果",
                    "card-flash-result",
                ));
            }
            if title.contains("获得卡牌") || title.contains("获得诅咒卡牌") {
                return Some(
                    Recognition::page(8, None, pixels, "获得卡牌提示", "tw-ocr-notice-close")
                        .mark("cardReceiptNotice", json!(true)),
                );
            }
            if title.contains("卡牌移除完成") || title.contains("删除卡牌完成") {
                return Some(
                    Recognition::page(8, None, pixels, "通知提示", "tw-ocr-notice-close")
                        .mark("removalCompleteNotice", json!(true)),
                );
            }
            if title.contains("卡牌复制完成") || title.contains("复制卡牌完成") {
                return Some(
                    Recognition::page(8, None, pixels, "通知提示", "tw-ocr-notice-close")
                        .mark("copyCompleteNotice", json!(true)),
                );
            }
            if title.contains("征服新难度") {
                return Some(Recognition::page(
                    8,
                    None,
                    pixels,
                    "征服新难度提示",
                    "tw-ocr-notice-close",
                ));
            }
            if title.contains("探索记录") {
                return Some(Recognition::page(
                    8,
                    None,
                    pixels,
                    "探索记录解锁提示",
                    "tw-ocr-notice-close",
                ));
            }
            return Some(Recognition::page(
                8,
                None,
                pixels,
                "通知提示",
                "tw-ocr-notice-close",
            ));
        }
        // Communication retry / network error banner check
        let center_area = Rect {
            x: 340,
            y: 280,
            w: 600,
            h: 160,
        };
        if let Some(lines) =
            crate::entry_ocr::lines(pixels, ocr, crate::OcrSite::EntryTitle, center_area)
        {
            let joined: String = lines
                .iter()
                .map(|line| crate::item_ocr::normalize(&line.text))
                .collect();
            if joined.contains("通讯不稳定") || joined.contains("连线不稳定") {
                return Some(
                    Recognition::page(3, Some(4), pixels, "通讯不稳定重试", "tw-ocr-net-retry")
                        .mark("networkRetry", json!(true)),
                );
            }
        }
        None
    }

    fn s5_boss(
        &self,
        pixels: Pixels<'_>,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Option<Recognition> {
        let mut ready = colors(
            pixels,
            [[1067, 659, 246, 144, 48, 24], [1170, 685, 241, 129, 44, 24]],
            0,
            0,
        );
        if ready == Some(false)
            && colors(
                pixels,
                [
                    [1067, 659, 195, 195, 195, 18],
                    [1170, 685, 195, 195, 195, 18],
                ],
                0,
                0,
            ) != Some(true)
        {
            ready = None;
        }
        let points = [self.points("S5_BOSS_CHOICE"), self.points("S5_BOSS_CARDS")].concat();
        let layout_hit = layout(pixels, &points, &[]);
        let ocr_hit = if layout_hit {
            false
        } else {
            // When local patterns.json omits S5_BOSS_* masks or on Global zh-TW
            // ("請選擇在記憶的盡頭遭遇的BOSS。"), pre-filter with the bottom-right
            // confirm button + bottom divider star, then verify the prompt text via OCR.
            let divider_star = rgb_is(pixels, 640, 617, |rgb| {
                rgb.into_iter().min().unwrap() >= 200
            });
            ready.is_some()
                && divider_star
                && ocr.available()
                && crate::entry_ocr::lines(
                    pixels,
                    ocr,
                    crate::OcrSite::EntryTitle,
                    Rect {
                        x: 410,
                        y: 648,
                        w: 460,
                        h: 44,
                    },
                )
                .is_some_and(|lines| {
                    let prompt = lines
                        .iter()
                        .map(|line| crate::item_ocr::normalize(&line.text))
                        .collect::<String>()
                        .to_ascii_lowercase();
                    prompt.contains("记忆的尽头")
                        || prompt.contains("记忆尽头")
                        || prompt.contains("遭遇的boss")
                        || prompt.contains("遭遇的首领")
                        || prompt.contains("遭遇的头目")
                })
        };
        if !layout_hit && !ocr_hit {
            return None;
        }
        let ids = ["nb_en_00734", "nb_en_00735"];
        let prefer_ocr = !layout_hit || config.locale.as_deref() == Some("zh-TW");
        let candidates = [460, 820].map(|center| {
            let read_ocr = || {
                if !ocr.available() {
                    return None;
                }
                let lines = crate::entry_ocr::lines(
                    pixels,
                    ocr,
                    crate::OcrSite::EntryTitle,
                    Rect {
                        x: center - 105,
                        y: 492,
                        w: 210,
                        h: 38,
                    },
                )?;
                let name: String = lines
                    .iter()
                    .map(|line| crate::item_ocr::normalize(&line.text))
                    .collect();
                if name.contains("审判")
                    || name.contains("使者")
                    || name.contains("裁决")
                    || name.contains("炽天使")
                {
                    Some(ids[0])
                } else if name.contains("瓦尔特") || name.contains("劳特") || name.contains("洛缇") {
                    Some(ids[1])
                } else {
                    None
                }
            };
            if prefer_ocr {
                if let Some(id) = read_ocr() {
                    return Some(id);
                }
            }
            let title = mask_array([
                [63, 502, 1],
                [-34, 503, 1],
                [36, 509, 1],
                [-66, 511, 1],
                [61, 516, 1],
                [-5, 511, 0],
            ]);
            let inverse = title.map(|p| MaskPoint { on: !p.on, ..p });
            let matched = [title, inverse].map(|points| {
                [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
                    .into_iter()
                    .any(|(dx, dy)| pixels.mask(&points, 205, center + dx, dy, true))
            });
            match matched {
                [true, false] => Some(ids[0]),
                [false, true] => Some(ids[1]),
                _ if !prefer_ocr => read_ocr(),
                _ => None,
            }
        });
        let selected = [323, 683]
            .into_iter()
            .enumerate()
            .filter_map(|(i, x)| {
                // Both vertical borders turn pink. Require a whole edge on
                // exactly one card, even when the other edge is obscured.
                // Allow ±2px horizontal tolerance for 1080p->720p downscaling.
                [x, x + 275]
                    .into_iter()
                    .any(|edge| {
                        [0, -1, 1, -2, 2].into_iter().any(|dx| {
                            colors(
                                pixels,
                                [220, 324, 530].map(|y| [edge + dx, y, 138, 51, 95, 28]),
                                0,
                                0,
                            ) == Some(true)
                        })
                    })
                    .then_some(i)
            })
            .collect::<Vec<_>>();
        Some(
            Recognition::page(
                72,
                None,
                pixels,
                "记忆之末首领选择",
                if layout_hit {
                    "s5-boss-choice"
                } else {
                    "tw-ocr-s5-boss-choice"
                },
            )
            .mark("bossChoiceReady", json!(ready))
            .mark("bossCandidates", json!(candidates))
            .mark(
                "bossSelected",
                json!(if let [i] = selected.as_slice() {
                    Some(i)
                } else {
                    None
                }),
            ),
        )
    }

    fn dice(&self, pixels: Pixels<'_>, frame: Recognition) -> Recognition {
        if frame.frame.markers.contains_key("networkRetry")
            || !matches!(frame.frame.page_id, 2 | 3 | 39)
        {
            return frame;
        }
        let data = &self.assets.private().dice_flow;
        for stage in ["insufficient", "confirm", "reroll"] {
            let Some(groups) = data[stage].as_array() else {
                continue;
            };
            let matched = groups.iter().any(|points| {
                points.as_array().is_some_and(|points| {
                    points.iter().all(|p| {
                        p[2].as_str()
                            .and_then(|s| Color::parse(s, ColorOrder::Bgr).ok())
                            .is_some_and(|color| {
                                pixels
                                    .absolute(array_num(p, 0), array_num(p, 1))
                                    .is_some_and(|rgb| color.matches(rgb, 1.0))
                            })
                    })
                })
            });
            if matched {
                return Recognition::page(39, None, pixels, "掷骰界面", "dice-fixed-button-colors")
                    .mark("diceStage", json!(stage))
                    .mark("diceContinuePoint", data["points"]["continue"].clone())
                    .mark(
                        "diceCancelPoint",
                        data["points"][if stage == "insufficient" {
                            "insufficientCancel"
                        } else {
                            "cancel"
                        }]
                        .clone(),
                    );
            }
        }
        frame
    }

    fn safety(
        &self,
        pixels: Pixels<'_>,
        eval: &mut Eval<'_>,
        config: &Config,
        ocr: &dyn OcrProvider,
    ) -> Option<Recognition> {
        if colors(pixels, [[1130, 671, 248, 144, 48, 32]], 0, 0) != Some(true)
            || eval.top_season_mark() != Some(1)
        {
            return None;
        }
        let guards = self.defined_colors("SAFETY_EXIT_COLORS");
        let exit = layout(pixels, self.points("SAFETY_EXIT_ICON"), &guards);
        let page = |proof, ready| {
            // Meditation can leave the exit button and service captions visible
            // behind a gold flash. Only the centre of the scene is obscured.
            let bright = (150..=470).step_by(40).flat_map(|y| {
                (440..=840).step_by(40).filter(move |&x| {
                    pixels
                        .absolute(x, y)
                        .is_some_and(|[r, g, _]| r >= 235 && g >= 200)
                })
            });
            // Before the gold glow, the revealed card already has two bright
            // vertical borders against the dimmed safety area.
            let card_edges = [180, 260, 340, 420, 500].into_iter().filter(|&y| {
                let light = |x| {
                    pixels
                        .absolute(x, y)
                        .unwrap_or_default()
                        .map(i16::from)
                        .into_iter()
                        .sum::<i16>()
                };
                light(510) - light(508) >= 150 && light(770) - light(772) >= 150
            });
            if bright.count() >= 50 || card_edges.count() >= 4 {
                return Recognition::unknown(pixels, false, "safety-flash-reveal");
            }
            Recognition::page(21, None, pixels, "安全区界面", proof)
                .mark("safetyExitReady", json!(ready))
        };
        if exit {
            let private = self.assets.private();
            let spec = &private.safety_rest_unavailable;
            // Rest and training share the same 无法使用 caption, at different anchors.
            let rest = rect(&spec["rect"]);
            let training = Rect {
                x: 984,
                y: 140,
                w: 136,
                h: 52,
            };
            for area in [rest, training] {
                let Some(crop) = pixels.crop(area) else {
                    continue;
                };
                let Some(edges) = spec["edges"].as_array() else {
                    break;
                };
                let w = array_num(&spec["searchSize"], 0).min(area.w - 71);
                let h = array_num(&spec["searchSize"], 1).min(area.h - 11);
                let contrast = spec["minimumContrast"].as_i64()? as i16;
                let hit = spec["minimumHits"].as_u64()? as usize;
                let light = |x, y| crop.rgb(x, y).map(i16::from).into_iter().sum::<i16>();
                if (0..h).any(|dy| {
                    (0..w).any(|dx| {
                        edges
                            .iter()
                            .filter(|e| {
                                let x = array_num(e, 0) + dx;
                                let y = array_num(e, 1) + dy;
                                array_num(e, 2) as i16 * (light(x + 2, y) - light(x, y)) >= contrast
                            })
                            .count()
                            >= hit
                    })
                }) {
                    return Some(page("safety-exit-button", true));
                }
            }
            let shop = &private.safety_shop_title;
            let shape = Glyph::sample(pixels, rect(&shop["rect"]), |rgb| {
                let low = rgb.into_iter().min().unwrap();
                low >= 210 && rgb.into_iter().max().unwrap() - low < 35
            });
            if let Some(shape) = shape
                && shop["glyphs"]
                    .as_array()?
                    .iter()
                    .filter_map(Glyph::from_json)
                    .any(|model| similarity(&shape, &model, 0.80, 0.13) >= 0.80)
            {
                return Some(page("safety-shop-title", false));
            }
            if gold_flash(pixels, &json!(private.safety_gold_flash)).is_some() {
                return Some(page("safety-gold-card", false));
            }
        }
        if (exit || layout(pixels, self.points("SAFETY_EXIT_ICON_DIM"), &guards))
            && meditation_disabled(pixels, 16)
        {
            return Some(
                page("safety-meditation-disabled", false)
                    .mark("safetyMeditationDisabled", json!(true)),
            );
        }
        if config.locale.as_deref() == Some("zh-TW") && ocr.available() {
            let read_norm_site = |site: crate::OcrSite, area: Rect| -> Option<String> {
                let lines = crate::entry_ocr::lines(pixels, ocr, site, area)?;
                let joined: String = lines
                    .iter()
                    .map(|line| crate::item_ocr::normalize(&line.text))
                    .collect();
                (!joined.is_empty()).then_some(joined)
            };
            let read_norm = |area: Rect| read_norm_site(crate::OcrSite::EntryTitle, area);
            // Service captions ("訓練\n免費", "休息\n無法使用", "冥想\n無法使用") span
            // two lines, so prefer the detector-backed EntryList pass first.
            let read_multiline = |area: Rect| {
                read_norm_site(crate::OcrSite::EntryList, area)
                    .or_else(|| read_norm(area))
            };
            if read_norm(Rect {
                x: 1120,
                y: 644,
                w: 145,
                h: 52,
            })
            .is_some_and(|text| text.contains("离开"))
            {
                let meditation_off = read_multiline(Rect {
                    x: 980,
                    y: 415,
                    w: 145,
                    h: 60,
                })
                .is_some_and(|text| text.contains("无法使用"));
                let safety_service = meditation_off
                    || read_multiline(Rect {
                        x: 980,
                        y: 115,
                        w: 160,
                        h: 80,
                    })
                    .is_some_and(|text| text.contains("训练") || text.contains("无法使用"))
                    || read_multiline(Rect {
                        x: 355,
                        y: 525,
                        w: 140,
                        h: 75,
                    })
                    .is_some_and(|text| {
                        text.contains("休息") || text.contains("免费") || text.contains("无法使用")
                    })
                    || read_multiline(Rect {
                        x: 370,
                        y: 65,
                        w: 200,
                        h: 60,
                    })
                    .is_some_and(|text| text.contains("德朗") || text.contains("商店"));
                if safety_service {
                    return Some(page("tw-safety-exit-button", true));
                }
            }
        }
        None
    }
}

pub(super) fn meditation_disabled(pixels: Pixels<'_>, min_hits: usize) -> bool {
    let Some(crop) = pixels.crop(Rect {
        x: 984,
        y: 419,
        w: 136,
        h: 52,
    }) else {
        return false;
    };
    let points = [
        (1025, 452, -1),
        (1017, 439, -1),
        (1024, 438, -1),
        (1025, 443, -1),
        (1014, 441, 1),
        (1038, 438, 1),
        (1037, 447, 1),
        (1028, 443, 1),
        (1043, 450, -1),
        (1038, 443, 1),
        (1052, 443, -1),
        (1052, 453, -1),
        (1050, 450, 1),
        (1054, 448, 1),
        (1060, 451, -1),
        (1070, 450, 1),
        (1076, 454, 1),
        (1069, 454, 1),
        (1085, 452, -1),
        (1083, 445, 1),
    ];
    let light = |x, y| crop.rgb(x, y).map(i16::from).into_iter().sum::<i16>();
    (0..33).any(|dy| {
        (0..61).any(|dx| {
            points
                .iter()
                .filter(|&&(x, y, sign)| {
                    let x = x - 1014 + dx;
                    let y = y - 435 + dy;
                    sign * (light(x + 2, y) - light(x, y)) >= 120
                })
                .count()
                >= min_hits
        })
    })
}

#[cfg(test)]
mod tw_guard_tests {
    use super::interrupt_prompt;
    use crate::{FRAME_BYTES, RgbaFrame, Rotation};

    #[test]
    fn tall_one_line_reconnect_error_banner_matches_interrupt_prompt() {
        let mut raw = vec![15; FRAME_BYTES];
        let mut fill = |xs: std::ops::RangeInclusive<usize>,
                        ys: std::ops::RangeInclusive<usize>,
                        rgb: [u8; 3]| {
            for y in ys {
                for x in xs.clone() {
                    let i = (y * 1280 + x) * 4;
                    raw[i..i + 3].copy_from_slice(&rgb);
                }
            }
        };
        // Tall white error strip (y=288..=431) with dark border above/below
        fill(100..=1180, 288..=431, [245, 245, 245]);
        // Centered 1-line dark error text at y=354..=362
        fill(520..=760, 354..=362, [40, 40, 40]);
        // Bottom underline y=672 + tap icon + "點擊屏幕"
        fill(500..=780, 672..=673, [230, 230, 230]);
        for &(x, y) in &[(630, 614), (649, 614), (640, 620), (640, 633)] {
            fill(x..=x, y..=y, [230, 230, 230]);
        }
        for i in 0..4 {
            fill(602 + i * 21..=610 + i * 21, 650..=656, [230, 230, 230]);
        }
        let frame = RgbaFrame::new(raw).unwrap();
        assert!(interrupt_prompt(frame.view(Rotation::Normal, None)));
    }
}
