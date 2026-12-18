//! Fixed-pixel and glyph evidence for memory and mask choices. M1 markers stay unchanged.
use crate::{
    Color, ColorOrder, ColorPoint, Config, Glyph, MaskPoint, Pixels, Recognition, Recognizer, Rect,
    RgbaFrame, Search, item_ocr::ItemReader,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;
use sugar_assets::{Asset, Assets};
use sugar_core::{
    GoalActor, GoalName, LogicalPoint, PageId,
    power_handlers::{
        CounterShape, MarkFamily, MaskActorButton, MaskCounter, MaskMarkReceipt, MaskStage,
        MemoryCandidate, MemoryCounter, PowerEvidence,
    },
};

type Patterns = Vec<Vec<ColorPoint>>;

#[derive(Debug)]
struct NameGlyph {
    name: GoalName,
    locale: String,
    glyph: Glyph,
}

#[derive(Debug)]
struct Effect {
    name: GoalName,
    locale: String,
    family: String,
    bytes: Vec<u8>,
    count: usize,
}

#[derive(Debug)]
struct Receipt {
    name: GoalName,
    slot: usize,
    y: i32,
    bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct PowerDetector {
    memory: Vec<NameGlyph>,
    memory_ready: Vec<MaskPoint>,
    memory_zero: [Vec<MaskPoint>; 2],
    mask_groups: BTreeMap<String, Patterns>,
    actor_rectangles: [[i32; 4]; 3],
    actor_points: Vec<ColorPoint>,
    mask_high: f64,
    effects: Vec<Effect>,
    receipts: Vec<Receipt>,
}

#[derive(Clone, Copy)]
enum MemoryInk {
    White,
    Gold,
    Blue,
    Purple,
}

impl MemoryInk {
    const ALL: [Self; 4] = [Self::White, Self::Gold, Self::Blue, Self::Purple];

    fn matches(self, [r, g, b]: [u8; 3]) -> bool {
        let min = r.min(g).min(b);
        let max = r.max(g).max(b);
        match self {
            Self::White => min >= 210 && max - min < 35,
            Self::Gold => {
                (min >= 210 && max - min < 35) || (r >= 230 && g >= 200 && (55..=170).contains(&b))
            }
            // Rare (blue) memory titles have a bright cyan-white stroke core surrounded by a
            // darker blue glow halo (g <= 165); isolate the core so glyph matching stays sharp.
            Self::Blue => g >= 180 && b >= 230 && b.saturating_sub(r) >= 55,
            // Mythic (purple) memory titles have bright magenta-white stroke cores.
            Self::Purple => r >= 195 && b >= 215 && r.saturating_sub(g) >= 35,
        }
    }
}

fn memory_glyph(pixels: Pixels<'_>, rect: Rect, ink: MemoryInk) -> Option<Glyph> {
    Glyph::sample(pixels, rect, |rgb| ink.matches(rgb))
}

impl PowerDetector {
    pub fn compile(assets: &Assets) -> Result<Self> {
        let entry = assets.entry();
        let pattern = |name: &str| -> Result<Vec<MaskPoint>> {
            entry
                .patterns
                .get(name)
                .with_context(|| format!("power pattern {name}"))?
                .iter()
                .map(|row| {
                    let values: Vec<i32> = serde_json::from_value(row.clone())?;
                    match values.as_slice() {
                        [x, y, on] => Ok(MaskPoint {
                            x: *x,
                            y: *y,
                            on: *on != 0,
                            cut: None,
                        }),
                        [x, y, on, cut] => Ok(MaskPoint {
                            x: *x,
                            y: *y,
                            on: *on != 0,
                            cut: Some(u8::try_from(*cut)?),
                        }),
                        _ => anyhow::bail!("invalid power pattern {name}"),
                    }
                })
                .collect()
        };
        let memory = match assets.entries.get("object_data.json") {
            Some(Asset::Objects(rows)) => rows
                .memories
                .iter()
                .filter_map(|row| {
                    Some(NameGlyph {
                        name: GoalName::from(row["name"].as_str()?),
                        locale: row["locale"].as_str().unwrap_or("zh-CN").to_owned(),
                        glyph: Glyph::from_json(&row["glyph"])?,
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        let effects = match assets.entries.get("mask_effects.json") {
            Some(Asset::MaskEffects(rows)) => rows
                .iter()
                .map(|row| {
                    Ok(Effect {
                        name: GoalName::from(row.name.as_str()),
                        locale: row.locale.clone(),
                        family: row.family.clone(),
                        bytes: from_hex(&row.bits)?,
                        count: row.count,
                    })
                })
                .collect::<Result<_>>()?,
            _ => Vec::new(),
        };
        let bank = &assets.private().mask_flow;
        let order = match bank.get("colorOrder").and_then(Value::as_str) {
            Some("BGR") => ColorOrder::Bgr,
            Some("RGB") => ColorOrder::Rgb,
            _ => anyhow::bail!("unknown mask color order"),
        };
        let color_points = |row: &Value, field: &str| -> Result<Vec<ColorPoint>> {
            row.as_array()
                .context("mask color rows")?
                .iter()
                .map(|point| {
                    let [x, y]: [i32; 2] = serde_json::from_value(point[field].clone())?;
                    let color =
                        Color::parse(point["rawColor"].as_str().context("mask color")?, order)?;
                    Ok(ColorPoint { x, y, color })
                })
                .collect()
        };
        let mask_groups = bank
            .get("groups")
            .and_then(Value::as_object)
            .context("mask groups")?
            .iter()
            .map(|(key, rows)| {
                let group = rows
                    .as_array()
                    .context("mask variants")?
                    .iter()
                    .map(|row| color_points(row, "rawXY"))
                    .collect::<Result<_>>()?;
                Ok((key.clone(), group))
            })
            .collect::<Result<_>>()?;
        let actor = bank.get("actorButton").context("mask actor buttons")?;
        let actor_rectangles = serde_json::from_value(actor["rectangles"].clone())?;
        let actor_points = color_points(&actor["points"], "rawOffset")?;
        ensure!(!actor_points.is_empty(), "missing mask actor colors");
        let data: Value = serde_json::from_str(include_str!(concat!(
            env!("OUT_DIR"),
            "/power_receipts.json"
        )))?;
        let receipts = data["templates"]
            .as_array()
            .context("missing pinned mask receipt data")?
            .iter()
            .map(|row| {
                let (name, slot, y, _original, text): (String, usize, i32, String, String) =
                    serde_json::from_value(row.clone())?;
                let bytes = from_hex(&text)?;
                ensure!(
                    slot < 2 && (370..570).contains(&y),
                    "invalid receipt template position"
                );
                Ok(Receipt {
                    name: name.into(),
                    slot,
                    y,
                    bytes,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            memory,
            memory_ready: pattern("memoryCardReady")?,
            memory_zero: [
                pattern("memoryRefreshZero")?,
                pattern("memoryRefreshZeroCloud")?,
            ],
            mask_groups,
            actor_rectangles,
            actor_points,
            mask_high: assets.scenes().source_precision.high_base,
            effects,
            receipts,
        })
    }

    pub fn read(
        &self,
        reader: &Recognizer<'_>,
        image: &RgbaFrame,
        observation: &Recognition,
        config: &Config,
        actor: Option<GoalActor>,
    ) -> PowerEvidence {
        self.read_with_items(reader, image, observation, config, actor, None)
    }

    pub(crate) fn read_with_items(
        &self,
        reader: &Recognizer<'_>,
        image: &RgbaFrame,
        observation: &Recognition,
        config: &Config,
        actor: Option<GoalActor>,
        items: Option<ItemReader<'_>>,
    ) -> PowerEvidence {
        let mut evidence = PowerEvidence::default();
        let Some(page) = PageId::from_raw(observation.frame.page_id) else {
            return evidence;
        };
        if !observation.frame.known
            || observation.frame.incomplete
            || observation
                .frame
                .markers
                .get("networkRetry")
                .and_then(Value::as_bool)
                == Some(true)
        {
            return evidence;
        }
        let pixels = reader.rule_pixels(image, observation);
        let locale = config.locale.as_deref().unwrap_or("zh-CN");
        let mut eval = reader.rule_eval(pixels, config);
        if matches!(
            page,
            PageId::MaskOffer | PageId::MemoryOffer | PageId::MemoryReplacement
        ) {
            evidence.confirmation_ready = standard_confirm(pixels);
            (evidence.selected_center, evidence.selection_readable) = selected_card(pixels, page);
        }
        match page {
            PageId::MemoryOffer | PageId::MemoryReplacement => {
                let offer = page == PageId::MemoryOffer;
                let top = if offer { 163 } else { 195 };
                let mut ready = memory_cost_corners(pixels, &self.memory_ready, top);
                let corners = ready.iter().filter(|&&visible| visible).count();
                let layout = corners == 3 || (offer && corners == 2);
                for (index, candidate) in evidence.candidates.iter_mut().enumerate() {
                    let offset = 322 * index as i32;
                    let (x, y) = if offer { (508, 160) } else { (476, 192) };
                    let area = Rect {
                        x: 248 + offset,
                        y,
                        w: 185,
                        h: 29,
                    };
                    candidate.title = if let Some(items) = items {
                        // 两个费用角已定位整排时，第三张有正文就能独立读数。
                        // 标题失读仍由该槽复核，不能让另外两张一直等加载。
                        if layout && !ready[index] {
                            ready[index] = memory_body_visible(pixels, offset);
                        }
                        (layout && ready[index])
                            .then(|| {
                                if matches!(locale, "zh-CN" | "zh-TW") {
                                    self.offer_title(pixels, area, items, locale)
                                } else {
                                    items.memory(pixels, area)
                                }
                            })
                            .flatten()
                    } else {
                        self.memory_title(pixels, area, locale)
                    };
                    candidate.recommended = eval
                        .probe("判据_变更记忆卡牌推荐", &[x, 209 + offset])
                        .map(|value| value == 1);
                    if offer {
                        *candidate =
                            self.memory_offer(reader, pixels, config, candidate.clone(), offset);
                        if layout
                            && ready[index]
                            && let Some(items) = items
                        {
                            candidate.refresh_remaining = items.memory_refresh(pixels, index as u8);
                            if let Some(remaining) = candidate.refresh_remaining {
                                candidate.refresh_exhausted =
                                    candidate.refresh_available == Some(false) && remaining == 0;
                            }
                        }
                    }
                }
                evidence.cards_ready = Some(ready.into_iter().all(|visible| visible));
            }
            PageId::Workshop => {
                if let Some(items) = items {
                    // The level is left of the title. Keep all strokes down to y=239
                    // and stop before the first effect line at y=246.
                    evidence.workshop_title = items.memory(
                        pixels,
                        Rect {
                            x: 568,
                            y: 212,
                            w: 185,
                            h: 32,
                        },
                    );
                }
                evidence.workshop_process =
                    eval.probe("判据_记忆加工余裕", &[]).map(|value| value == 1);
                evidence.workshop_change =
                    eval.probe("判据_记忆变更余裕", &[]).map(|value| value == 1);
            }
            PageId::MemoryUpgrade => {
                if let Some(items) = items {
                    evidence.upgrade_titles = [326, 801].map(|x| {
                        items.memory(
                            pixels,
                            Rect {
                                x,
                                y: 181,
                                w: 205,
                                h: 37,
                            },
                        )
                    });
                }
            }
            PageId::MaskOffer => {
                let count = mask_body_refresh_count(pixels);
                // A failed match on the refresh icon alone does not prove that the count is zero.
                evidence.mask.refresh_available = count
                    .map(|count| count > 0)
                    .or_else(|| self.group(pixels, "maskRefresh").filter(|&enabled| enabled));
                evidence.mask.refresh_counter = count
                    .map(MaskCounter::Count)
                    .or_else(|| mask_counter(pixels, false));
                use sugar_core::power_handlers::{MaskLayout, MaskPortraits};
                let centers = mask_card_centers(pixels).unwrap_or_default();
                let portrait = |x| crate::power_portrait::portrait(pixels, x);
                let body = |center| match items {
                    Some(items) => items.mask_body(pixels, mask_body_area(center)),
                    None => self.mask_body(reader, pixels, config, center - MASK_THREE[0], locale),
                };
                if centers == MASK_TWO {
                    evidence.mask.layout = MaskLayout::Two;
                    if let [Some(a), Some(b)] = MASK_TWO.map(portrait) {
                        evidence.mask.portraits = Some(MaskPortraits::Two([a, b]));
                    }
                    evidence.mask.two_card_bodies = Some(MASK_TWO.map(|x| (x as u16, body(x))));
                } else if centers == MASK_THREE {
                    evidence.mask.layout = MaskLayout::Three;
                    if let Some(actor) = actor {
                        evidence.mask.portraits = Some(match MASK_THREE.map(portrait) {
                            [Some(a), Some(b), Some(c)] => MaskPortraits::Three([a, b, c]),
                            partial => MaskPortraits::PartialThree(partial),
                        });
                        evidence.mask.body_name = body(MASK_THREE[actor_index(actor)]);
                    }
                }
            }
            PageId::MaskEngraving => {
                evidence.mask.escape_menu_collapsed = eval
                    .probe("判据_右上沉三标颜色", &[])
                    .map(|value| value == 1);
                evidence.mask.stage = self.mask_stage(pixels);
                match evidence.mask.stage {
                    Some(MaskStage::Actor) => {
                        if let Some(actor) = actor {
                            evidence.mask.actor_button =
                                self.actor_button(pixels, actor_index(actor));
                        }
                    }
                    Some(MaskStage::Offer) => {
                        evidence.mask.selected_actor = selected_actor(pixels);
                        evidence.mask.slots = mark_slots(pixels, false);
                        if let Some(items) = items
                            && evidence.mask.selected_actor.is_some()
                            && let Some([first, _]) = evidence.mask.slots
                            && let Some(area) = equipped_mask_area(pixels, first)
                        {
                            evidence.mask.equipped_body_name =
                                items.equipped_mask(pixels, area, first.is_some());
                        }
                        evidence.mask.refresh_available = self.group(pixels, "engravingRefresh");
                        evidence.mask.refresh_counter = mask_counter(pixels, true);
                        evidence.mask.engraving_refresh_remaining =
                            engraving_refresh_remaining(pixels);
                        let family = mark_symbol(pixels, 693, 391, None).flatten();
                        evidence.mask.mark_family = family;
                        evidence.mask.mark_name = if let Some(items) = items {
                            family.and_then(|family| {
                                items.mask_mark(
                                    pixels,
                                    Rect {
                                        x: 752,
                                        y: 344,
                                        w: 400,
                                        h: 92,
                                    },
                                    Some(family),
                                    false,
                                )
                            })
                        } else {
                            self.mask_mark(reader, pixels, config, family, locale)
                        };
                        if let Some(name) = &evidence.mask.mark_name
                            && matches!(locale, "zh-CN" | "zh-TW")
                        {
                            evidence.mask.mark_receipt_supported = if items.is_some() {
                                [true; 2]
                            } else {
                                [0, 1].map(|slot| {
                                    self.receipts.iter().any(|receipt| {
                                        receipt.slot == slot && &receipt.name == name
                                    })
                                })
                            };
                        }
                    }
                    _ => {}
                }
            }
            PageId::Notice if matches!(locale, "zh-CN" | "zh-TW") => {
                let slots = mark_slots(pixels, true);
                if let Some(items) = items
                    && slots.is_none_or(|slots| slots == [None, None])
                {
                    evidence.mask.body_receipt_name = items.mask_body_receipt(pixels);
                }
                if let Some(slots) = slots {
                    evidence.mask.mark_receipts = if let Some(items) = items {
                        latest_mask_receipt(slots, |family| {
                            items.mask_mark(
                                pixels,
                                Rect {
                                    x: 514,
                                    y: 365,
                                    w: 284,
                                    h: 209,
                                },
                                Some(family),
                                true,
                            )
                        })
                    } else {
                        [0, 1].map(|slot| {
                            self.receipt_name(pixels, slot)
                                .map(|known_name| MaskMarkReceipt { known_name, slots })
                        })
                    };
                }
            }
            _ => {}
        }
        evidence
    }

    fn memory_offer(
        &self,
        reader: &Recognizer<'_>,
        pixels: Pixels<'_>,
        config: &Config,
        mut candidate: MemoryCandidate,
        offset: i32,
    ) -> MemoryCandidate {
        candidate.effect = model(
            reader,
            pixels,
            config,
            "判据_记忆纹",
            [433, 484, 252 + offset, 407 + offset],
        );
        candidate.refresh_available = memory_refresh(pixels, offset);
        candidate.refresh_exhausted = candidate.refresh_available == Some(false)
            && self
                .memory_zero
                .iter()
                .any(|pattern| pixels.mask(pattern, 220, offset, 0, true));
        candidate.counter = memory_counter(pixels, offset);
        candidate
    }

    pub fn read_memory_title(&self, pixels: Pixels<'_>, locale: &str) -> Option<GoalName> {
        self.memory_title(
            pixels,
            Rect {
                x: 204,
                y: 182,
                w: 185,
                h: 29,
            },
            locale,
        )
    }

    // Only the three-card offer/replacement layouts share this fixed 185x29 title box.
    // Exact glyphs skip OCR; OCR handles names without templates (e.g. zh-TW 記憶：約定),
    // and fuzzy glyph matching across White/Gold/Blue/Purple rarities recovers glow-damaged titles.
    fn offer_title(
        &self,
        pixels: Pixels<'_>,
        area: Rect,
        items: ItemReader<'_>,
        locale: &str,
    ) -> Option<GoalName> {
        self.memory_title(pixels, area, locale)
            .or_else(|| items.memory(pixels, area))
            .or_else(|| {
                for ink in [MemoryInk::Gold, MemoryInk::Blue, MemoryInk::Purple] {
                    let Some(sample) = memory_glyph(pixels, area, ink) else {
                        continue;
                    };
                    if sample.ink_count() < 20 {
                        continue;
                    }
                    let mut names = self.memory.iter().filter(|row| {
                        (row.locale == locale || row.locale == "zh-CN")
                            && crate::similarity(&sample, &row.glyph, 0.80, 0.09) >= 0.88
                    });
                    if let Some(first) = names.next().map(|row| &row.name)
                        && names.all(|row| row.name == *first)
                    {
                        return Some(first.clone());
                    }
                }
                None
            })
    }

    fn memory_title(&self, pixels: Pixels<'_>, rect: Rect, locale: &str) -> Option<GoalName> {
        for ink in MemoryInk::ALL {
            let Some(glyph) = memory_glyph(pixels, rect, ink) else {
                continue;
            };
            if glyph.ink_count() < 20 {
                continue;
            }
            let mut names = self
                .memory
                .iter()
                .filter(|row| {
                    (row.locale == locale || row.locale == "zh-CN")
                        && row.glyph.w == glyph.w
                        && row.glyph.h == glyph.h
                        && row.glyph.bits() == glyph.bits()
                })
                .map(|row| &row.name);
            if let Some(first) = names.next()
                && names.all(|name| name == first)
            {
                return Some(first.clone());
            }
        }
        None
    }

    fn group(&self, pixels: Pixels<'_>, key: &str) -> Option<bool> {
        let groups = self.mask_groups.get(key)?;
        // 竖屏模板的 y 轴对应画面横向。每次只平移整组，避免拼出不存在的按钮。
        let offsets: &[i32] = if key == "engravingRefresh" {
            &[0, -1, 1]
        } else {
            &[0]
        };
        let mut unread = false;
        for &by in offsets {
            for group in groups {
                match pixels.group(group, 0, by, self.search()) {
                    Some(true) => return Some(true),
                    inexact => unread |= inexact.is_none(),
                }
            }
        }
        (!unread).then_some(false)
    }

    fn search(&self) -> Search {
        Search {
            dx: 0.0,
            dy: 0.0,
            rate: 1.0,
            precision: self.mask_high,
        }
    }

    fn mask_stage(&self, pixels: Pixels<'_>) -> Option<MaskStage> {
        if self.group(pixels, "engravingPage") != Some(true) {
            // 只将同一模板的确认按钮边缘两点左移一像素，其余区域仍须原位命中。
            let groups = self.mask_groups.get("engravingPage")?;
            let shifted = groups.iter().any(|points| {
                let Some((button, rest)) = points.split_at_checked(2) else {
                    return false;
                };
                pixels.group(button, 0, -1, self.search()) == Some(true)
                    && pixels.group(rest, 0, 0, self.search()) == Some(true)
            });
            if !shifted {
                return None;
            }
        }
        [
            ("actorPrompt", MaskStage::Actor),
            ("replacementPrompt", MaskStage::Replacement),
            ("engravingConfirm", MaskStage::Offer),
        ]
        .into_iter()
        .find_map(|(key, stage)| (self.group(pixels, key) == Some(true)).then_some(stage))
    }

    fn actor_button(&self, pixels: Pixels<'_>, index: usize) -> Option<MaskActorButton> {
        let [left, top, right, bottom] = self.actor_rectangles[index];
        let mut unread = false;
        for y in top..=bottom {
            for x in left..=right {
                let Some(rgb) = pixels.absolute(x, y) else {
                    unread = true;
                    continue;
                };
                if self.actor_points[0].color.matches(rgb, self.mask_high)
                    && pixels.group(&self.actor_points, 719 - y, x, self.search()) == Some(true)
                {
                    let point = LogicalPoint::new((x + 20) as u16, (y + 20) as u16);
                    return point.in_bounds().then_some(MaskActorButton::Present(point));
                }
            }
        }
        (!unread).then_some(MaskActorButton::Absent)
    }

    fn mask_body(
        &self,
        reader: &Recognizer<'_>,
        pixels: Pixels<'_>,
        config: &Config,
        offset: i32,
        locale: &str,
    ) -> Option<GoalName> {
        if let Some(name) = self.effect_name(
            pixels,
            "body",
            Rect {
                x: 177 + offset,
                y: 409,
                w: 240,
                h: 128,
            },
            locale,
        ) {
            return Some(name);
        }
        let shape = model(
            reader,
            pixels,
            config,
            "判据_面具纹",
            [413, 462, 229 + offset, 378 + offset],
        )?;
        let (probe, accepted): (&str, &[&str]) = match shape.as_str() {
            "白模" => (
                "判据_面具白模辞",
                &["丢牌增伤", "丢安息牌", "移攻击牌", "堆墓增伤"],
            ),
            "黑模" => ("判据_面具黑模辞", &["击伤推迟"]),
            _ => return Some("无模".into()),
        };
        let word = model(
            reader,
            pixels,
            config,
            probe,
            [187, 307, 192 + offset, 405 + offset],
        )?;
        Some(if accepted.contains(&word.as_str()) {
            word
        } else {
            shape
        })
    }

    fn mask_mark(
        &self,
        reader: &Recognizer<'_>,
        pixels: Pixels<'_>,
        config: &Config,
        family: Option<MarkFamily>,
        locale: &str,
    ) -> Option<GoalName> {
        let (family_name, symbol, probe, accepted): (&str, &str, &str, &[&str]) = match family? {
            MarkFamily::Light => ("lux", "光刻", "判据_面具光刻文", &["己方增伤", "光之庇佑"]),
            MarkFamily::Dark => (
                "umbra",
                "暗刻",
                "判据_面具暗刻文",
                &["自身增伤", "被丢启动", "丟安息牌", "移面具牌"],
            ),
        };
        self.effect_name(
            pixels,
            family_name,
            Rect {
                x: 752,
                y: 344,
                w: 400,
                h: 92,
            },
            locale,
        )
        .or_else(|| {
            model(reader, pixels, config, probe, [297, 362, 760, 1139]).map(|word| {
                if accepted.contains(&word.as_str()) {
                    word
                } else {
                    symbol.into()
                }
            })
        })
    }

    fn effect_name(
        &self,
        pixels: Pixels<'_>,
        family: &str,
        rect: Rect,
        locale: &str,
    ) -> Option<GoalName> {
        let crop = pixels.crop(rect)?;
        let mut best = BTreeMap::new();
        for threshold in [170, 145] {
            let sample = pack_bits((0..rect.h).flat_map(|y| {
                (0..rect.w).map(move |x| {
                    let [r, g, b] = crop.rgb(x, y);
                    g >= threshold - 25 && r.max(g).max(b) >= threshold
                })
            }));
            let count = bits_count(&sample);
            if count < 20 {
                continue;
            }
            for effect in self
                .effects
                .iter()
                .filter(|row| row.family == family && row.locale == locale)
            {
                let score = dice_score(&sample, &effect.bytes, count, effect.count);
                let previous = best.entry(&effect.name).or_insert(0_f64);
                *previous = previous.max(score);
            }
        }
        winner(best, 0.86, 0.07, true)
    }

    fn receipt_name(&self, pixels: Pixels<'_>, slot: usize) -> Option<GoalName> {
        let mut samples = BTreeMap::new();
        let mut ranked = BTreeMap::new();
        for receipt in self.receipts.iter().filter(|receipt| receipt.slot == slot) {
            let sample = if let Some(sample) = samples.get(&receipt.y) {
                sample
            } else {
                let rect = Rect {
                    x: 520,
                    y: receipt.y,
                    w: 252,
                    h: 570 - receipt.y,
                };
                let crop = pixels.crop(rect)?;
                let sample = pack_bits((0..rect.h / 2).flat_map(|y| {
                    (0..rect.w / 2).map(move |x| {
                        [(0, 0), (0, 1), (1, 0), (1, 1)]
                            .into_iter()
                            .filter(|(dx, dy)| {
                                let [r, g, b] = crop.rgb(2 * x + dx, 2 * y + dy);
                                g >= 120 && r.max(g).max(b) >= 157
                            })
                            .count()
                            >= 2
                    })
                }));
                samples.entry(receipt.y).or_insert(sample)
            };
            let score = dice_score(
                sample,
                &receipt.bytes,
                bits_count(sample),
                bits_count(&receipt.bytes),
            );
            let best = ranked.entry(&receipt.name).or_insert(0_f64);
            *best = best.max(score);
        }
        winner(ranked, 0.93, 0.08, false)
    }
}

fn model(
    reader: &Recognizer<'_>,
    pixels: Pixels<'_>,
    config: &Config,
    name: &str,
    rect: [i32; 4],
) -> Option<GoalName> {
    let (word, score) =
        reader
            .rule_models()
            .identify(name, pixels, rect, config.locale.as_deref())?;
    (score >= 0.0).then(|| word.into())
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    let text = text.trim_start_matches("0x");
    ensure!(text.is_ascii(), "non-ASCII glyph hex");
    let mut out = Vec::with_capacity(text.len().div_ceil(2));
    let mut index = 0;
    if text.len() % 2 == 1 {
        out.push(u8::from_str_radix(&text[..1], 16)?);
        index = 1;
    }
    while index < text.len() {
        out.push(u8::from_str_radix(&text[index..index + 2], 16)?);
        index += 2;
    }
    Ok(out)
}

fn pack_bits(bits: impl IntoIterator<Item = bool>) -> Vec<u8> {
    let mut out = Vec::new();
    for (index, bit) in bits.into_iter().enumerate() {
        if index % 8 == 0 {
            out.push(0);
        }
        if bit {
            out[index / 8] |= 1 << (7 - index % 8);
        }
    }
    out
}

fn bits_count(bytes: &[u8]) -> usize {
    bytes.iter().map(|byte| byte.count_ones() as usize).sum()
}

fn dice_score(sample: &[u8], target: &[u8], sample_count: usize, target_count: usize) -> f64 {
    if sample_count + target_count == 0 {
        return 0.0;
    }
    let intersection = sample
        .iter()
        .rev()
        .zip(target.iter().rev())
        .map(|(a, b)| (a & b).count_ones())
        .sum::<u32>();
    2.0 * f64::from(intersection) / (sample_count + target_count) as f64
}

fn winner(
    scores: BTreeMap<&GoalName, f64>,
    minimum: f64,
    margin: f64,
    exact_wins: bool,
) -> Option<GoalName> {
    let mut scores = scores.into_iter().collect::<Vec<_>>();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (name, score) = *scores.first()?;
    (score >= minimum
        && scores.get(1).is_none_or(|(_, runner)| {
            score - runner >= margin || exact_wins && score == 1.0 && *runner < 1.0
        }))
    .then(|| name.clone())
}

pub(crate) fn memory_cost_corners(pixels: Pixels<'_>, points: &[MaskPoint], top: i32) -> [bool; 3] {
    [210, 532, 854].map(|left| {
        (-3..=3).any(|dy| (-3..=3).any(|dx| pixels.mask(points, 220, left + dx, top + dy, false)))
    })
}

fn memory_body_visible(pixels: Pixels<'_>, offset: i32) -> bool {
    // 正文区域应同时有暗底和亮字，排除白光及空白卡位。
    let mut dark = false;
    let mut light = false;
    for y in (360..528).step_by(24) {
        for x in (222..=414).step_by(24) {
            if let Some(rgb) = pixels.absolute(x + offset, y) {
                let sum = rgb.into_iter().map(u16::from).sum::<u16>();
                dark |= sum < 3 * 130;
                light |= sum > 3 * 160;
                if dark && light {
                    return true;
                }
            }
        }
    }
    false
}

fn memory_refresh(pixels: Pixels<'_>, offset: i32) -> Option<bool> {
    // 图标在 1080p->720p 下可能整体偏移 1 像素，三个采样点必须在同一位置同时通过。
    for dy in [0, -1] {
        'icon: for dx in [0, 1, -1] {
            let mut brightest = 0;
            for (x, y) in [(195, 602), (195, 583), (187, 591)] {
                let [r, g, b] = pixels.absolute(x + offset + dx, y + dy)?;
                let white = r.min(g).min(b);
                if white < 212 {
                    continue 'icon;
                }
                brightest = brightest.max(white);
            }
            if brightest >= 230 {
                return Some(true);
            }
        }
    }
    Some(false)
}

fn memory_counter(pixels: Pixels<'_>, offset: i32) -> Option<MemoryCounter> {
    let crop = pixels.crop(Rect {
        x: 410 + offset,
        y: 582,
        w: 20,
        h: 23,
    })?;
    MemoryCounter::from_bits((0..23).flat_map(|y| {
        (0..20).map(move |x| {
            let [r, g, b] = crop.rgb(x, y);
            r.min(g).min(b) >= 205
        })
    }))
}

fn standard_confirm(pixels: Pixels<'_>) -> Option<bool> {
    let mut hits = 0;
    // Sample the fill, away from the decorative ring on the right.
    for (x, y) in [(1050, 654), (1210, 654), (1050, 686), (1210, 686)] {
        let [r, g, b] = pixels.absolute(x, y)?;
        hits += usize::from(r > 190 && (75..=190).contains(&g) && b < 100);
    }
    Some(hits >= 3)
}

const MASK_THREE: [i32; 3] = [292, 662, 1032];
const MASK_TWO: [i32; 2] = [477, 847];
const MASK_EDGES: (i32, i32) = (165, 569);

// The selected card on the left of the engraving page carries the base effect
// above any applied marks. The right-hand offer belongs to a different item.
fn equipped_mask_area(pixels: Pixels<'_>, first: Option<MarkFamily>) -> Option<Rect> {
    for (x, y) in [(199, 208), (394, 208), (199, 590), (394, 590)] {
        let [r, g, b] = pixels.absolute(x, y)?;
        if r.min(g).min(b) < 150 || r.max(g).max(b) - r.min(g).min(b) > 60 {
            return None;
        }
    }
    let bottom = if let Some(family) = first {
        // A coloured glyph precedes the first engraving clause on a 24 px grid.
        // If it cannot be located, don't treat a partial effect as a receipt.
        let icon = [406, 430, 454, 478, 502, 526, 550].into_iter().find(|y| {
            let mut count = 0;
            for dy in -7..=9 {
                for x in 195..302 {
                    let Some([r, g, b]) = pixels.absolute(x, y + dy) else {
                        return false;
                    };
                    count += usize::from(match family {
                        MarkFamily::Dark => (51..183).contains(&r) && g < 133 && b >= 212,
                        MarkFamily::Light => r > 225 && (139..215).contains(&g) && b < 57,
                    });
                }
            }
            count >= 75
        })?;
        icon - 11
    } else {
        567
    };
    Some(Rect {
        x: 187,
        y: bottom - 134,
        w: 233,
        h: 134,
    })
}

fn mask_body_area(center: i32) -> Rect {
    Rect {
        x: center - 115,
        y: 409,
        w: 240,
        h: 140,
    }
}

fn mask_card_centers(pixels: Pixels<'_>) -> Option<&'static [i32]> {
    let present = |center| {
        [MASK_EDGES.0, MASK_EDGES.1 - 7].into_iter().all(|top| {
            [center - 114, center + 114].into_iter().all(|x| {
                let Some(corner) = pixels.crop(Rect {
                    x: x - 2,
                    y: top,
                    w: 5,
                    h: 5,
                }) else {
                    return false;
                };
                (0..5)
                    .flat_map(|y| (0..5).map(move |x| corner.rgb(x, y)))
                    .filter(|&[r, g, b]| {
                        let min = r.min(g).min(b);
                        min >= 135 && r.max(g).max(b) - min <= 73
                    })
                    .take(4)
                    .count()
                    == 4
            })
        })
    };
    match MASK_THREE.map(present) {
        [true, true, true] => Some(&MASK_THREE),
        [false, _, false] if MASK_TWO.into_iter().all(present) => Some(&MASK_TWO),
        _ => None,
    }
}

pub(crate) fn latest_mask_receipt(
    slots: [Option<MarkFamily>; 2],
    read: impl FnOnce(MarkFamily) -> Option<GoalName>,
) -> [Option<MaskMarkReceipt>; 2] {
    let index = usize::from(slots[1].is_some());
    let mut result = [None, None];
    if let Some(family) = slots[index]
        && let Some(known_name) = read(family)
        && crate::item_ocr::mask_mark_matches_family(&known_name, family)
    {
        result[index] = Some(MaskMarkReceipt { known_name, slots });
    }
    result
}

fn selected_card(pixels: Pixels<'_>, page: PageId) -> (Option<u16>, bool) {
    let (centers, top, bottom): (&[i32], i32, i32) = match page {
        PageId::MaskOffer => (
            &[
                MASK_THREE[0],
                MASK_THREE[1],
                MASK_THREE[2],
                MASK_TWO[0],
                MASK_TWO[1],
            ],
            MASK_EDGES.0,
            MASK_EDGES.1,
        ),
        PageId::MemoryOffer => (&[318, 640, 962], 137, 562),
        _ => (&[318, 640, 962], 169, 593),
    };
    let mut complete = true;
    let mut count = 0;
    let mut selected = None;
    for center in centers {
        let mut highlight = card_highlight(pixels, *center, top, bottom);
        if page == PageId::MemoryOffer && highlight == Some(false) {
            // The whole card moves together. Never combine edges from different offsets.
            highlight =
                Some([-1, 1, -2, 2].into_iter().any(|dy| {
                    card_highlight(pixels, *center, top + dy, bottom + dy) == Some(true)
                }));
        }
        match highlight {
            Some(true) => {
                count += 1;
                selected = Some(*center as u16);
            }
            Some(false) => {}
            None => complete = false,
        }
    }
    if count == 1 {
        (selected, true)
    } else {
        (None, complete)
    }
}

fn card_highlight(pixels: Pixels<'_>, center: i32, top: i32, bottom: i32) -> Option<bool> {
    let mut verified = true;
    for (edge, direction) in [(top, -1), (bottom, 1)] {
        for x in [center - 70, center + 70] {
            let mut colors = [[0; 3]; 6];
            for (offset, color) in (-1..5).zip(&mut colors) {
                *color = pixels.absolute(x, edge + offset * direction)?;
            }
            let border = colors[..4]
                .iter()
                .any(|&[r, g, b]| r >= 238 && g >= 215 && i16::from(r) - i16::from(b) >= 20);
            let glow = colors[2..].iter().any(|&[r, g, b]| {
                r >= 180
                    && g >= 90
                    && i16::from(r) - i16::from(g) >= 45
                    && i16::from(r) - i16::from(b) >= 100
            });
            verified &= border && glow;
        }
    }
    Some(verified)
}

fn mask_body_refresh_count(pixels: Pixels<'_>) -> Option<u8> {
    // Fixed game digits 0–3 from the CN mask reward refresh control, in screen order.
    const DIGITS: [[u16; 19]; 4] = [
        [
            0x0F00, 0x7FC0, 0x70E0, 0xE060, 0xE060, 0xE060, 0xE060, 0xE060, 0xE060, 0xE060, 0xE060,
            0xE060, 0xE060, 0xE060, 0xE060, 0x6060, 0x7FE0, 0x3FC0, 0,
        ],
        [
            0x3C00, 0x3F00, 0x3F80, 0x3F80, 0x3980, 0x3800, 0x3800, 0x3800, 0x3800, 0x3800, 0x3800,
            0x3800, 0x3800, 0x3800, 0x3800, 0x3800, 0x3800, 0x3800, 0,
        ],
        [
            0x1F80, 0x7FE0, 0x7FE0, 0x70F0, 0xE070, 0xE070, 0x7000, 0x7000, 0x7800, 0x3E00, 0x0F00,
            0x0780, 0x03C0, 0x01E0, 0x00F0, 0x00F0, 0xFFF0, 0xFFF0, 0x7FE0,
        ],
        [
            0x1FC0, 0x7FE0, 0x7FF0, 0xF070, 0xE070, 0xE070, 0xE000, 0x7000, 0x7E00, 0x3E00, 0x7C00,
            0xF000, 0xE060, 0xE070, 0xE070, 0x70F0, 0x7FE0, 0x3FC0, 0x0600,
        ],
    ];
    let ink = |[r, g, b]: [u8; 3], threshold| {
        let min = r.min(g).min(b);
        min >= threshold && r.max(g).max(b) - min < 35
    };
    // Two parts of the adjacent /3 suffix verify the counter's location. The game
    // dims the whole counter when exhausted, so its zero has a separate threshold.
    let suffix = [(372, 667), (382, 662), (383, 677)];
    if !suffix
        .into_iter()
        .all(|(x, y)| pixels.absolute(x, y).is_some_and(|rgb| ink(rgb, 125)))
    {
        return None;
    }
    let crop = pixels.crop(Rect {
        x: 351,
        y: 661,
        w: 16,
        h: 19,
    })?;
    let mut rows = [0; 19];
    for (y, row) in rows.iter_mut().enumerate() {
        for x in 0..16 {
            *row |= u16::from(ink(crop.rgb(x, y as i32), 125)) << x;
        }
    }
    let mut matched = DIGITS.iter().enumerate().filter(|(_, digit)| {
        digit
            .iter()
            .zip(rows)
            .map(|(&expected, actual)| (expected ^ actual).count_ones())
            .sum::<u32>()
            <= 18
    });
    let (count, _) = matched.next()?;
    (matched.next().is_none()
        && (count == 0
            || suffix
                .into_iter()
                .all(|(x, y)| pixels.absolute(x, y).is_some_and(|rgb| ink(rgb, 200)))))
    .then_some(count as u8)
}

// The engraving button has smaller digits than the body offer. Read the
// fraction for diagnostics only; never use it to authorize another refresh.
fn engraving_refresh_remaining(pixels: Pixels<'_>) -> Option<u8> {
    let crop = pixels.crop(Rect {
        x: 1155,
        y: 474,
        w: 30,
        h: 15,
    })?;
    let lit = |x, y| {
        let [r, g, b] = crop.rgb(x, y);
        let min = r.min(g).min(b);
        min >= 125 && r.max(g).max(b) - min < 35
    };
    // Verify the slash, the /3 denominator, and a dark gap on either side.
    if ![
        (16, 2),
        (14, 8),
        (13, 13),
        (22, 1),
        (25, 7),
        (23, 13),
        (7, 1),
        (8, 13),
    ]
    .into_iter()
    .all(|(x, y)| lit(x, y))
        || lit(11, 6)
        || lit(18, 6)
    {
        return None;
    }
    match [
        lit(3, 2),
        lit(3, 7),
        lit(6, 7),
        lit(3, 11),
        lit(9, 11),
        lit(6, 13),
    ] {
        [true, true, false, true, true, true] => Some(0),
        [false, false, false, false, false, false] if (3..=12).all(|y| lit(7, y)) => Some(1),
        [true, false, true, true, false, true] => Some(2),
        [true, false, true, true, true, true] => Some(3),
        _ => None,
    }
}

fn mask_counter(pixels: Pixels<'_>, engraving: bool) -> Option<MaskCounter> {
    let rect = if engraving {
        Rect {
            x: 1155,
            y: 470,
            w: 13,
            h: 24,
        }
    } else {
        Rect {
            x: 351,
            y: 658,
            w: 17,
            h: 26,
        }
    };
    let glyph = Glyph::sample(pixels, rect, |[r, g, b]| {
        let min = r.min(g).min(b);
        min >= 210 && r.max(g).max(b) - min < 35
    })?;
    if glyph.ink_count() < 20 || !(10..=20).contains(&glyph.h) {
        return None;
    }
    CounterShape::from_bits(glyph.w, glyph.h, glyph.bits()).map(MaskCounter::Shape)
}

fn actor_index(actor: GoalActor) -> usize {
    match actor {
        GoalActor::Top => 0,
        GoalActor::Middle => 1,
        GoalActor::Bottom => 2,
    }
}

fn selected_actor(pixels: Pixels<'_>) -> Option<GoalActor> {
    let mut selected = None;
    for (index, center) in [297, 400, 503].into_iter().enumerate() {
        let mut hits = 0;
        for (x, dy) in [(145, -20), (150, -10), (150, 10), (145, 20)] {
            let [r, g, b] = pixels.absolute(x, center + dy)?;
            hits += usize::from(
                r >= 55
                    && g >= 35
                    && i16::from(r) - i16::from(g) >= 15
                    && i16::from(g) - i16::from(b) >= 8,
            );
        }
        if hits == 4 {
            if selected.is_some() {
                return None;
            }
            selected = Some([GoalActor::Top, GoalActor::Middle, GoalActor::Bottom][index]);
        }
    }
    selected
}

fn mark_symbol(
    pixels: Pixels<'_>,
    x: i32,
    y: i32,
    alternate: Option<(i32, i32)>,
) -> Option<Option<MarkFamily>> {
    let colors = [(-13, -3), (-10, 0), (10, 0), (0, -10), (0, 10), (10, 5)]
        .map(|(dx, dy)| pixels.absolute(x + dx, y + dy));
    let colors = colors.into_iter().collect::<Option<Vec<_>>>()?;
    if colors
        .iter()
        .filter(|&&[r, g, b]| {
            i16::from(b) - i16::from(r) >= 20 && i16::from(b) - i16::from(g) >= 35
        })
        .count()
        >= 3
    {
        return Some(Some(MarkFamily::Dark));
    }
    if colors
        .iter()
        .filter(|&&[r, g, b]| r >= g && i16::from(g) - i16::from(b) >= 24)
        .count()
        >= 3
    {
        return Some(Some(MarkFamily::Light));
    }
    let neutral = |[r, g, b]: [u8; 3], ceiling, spread| {
        let max = r.max(g).max(b);
        max <= ceiling && max - r.min(g).min(b) <= spread
    };
    if colors.iter().filter(|&&rgb| neutral(rgb, 115, 12)).count() >= 5 {
        return Some(None);
    }
    if let Some((x, y)) = alternate
        && colors.iter().all(|&rgb| neutral(rgb, 130, 42))
        && mark_symbol(pixels, x, y, None) == Some(None)
    {
        return Some(None);
    }
    None
}

pub(crate) fn mark_slots(pixels: Pixels<'_>, receipt: bool) -> Option<[Option<MarkFamily>; 2]> {
    if receipt {
        let title = [
            (595, 72, true),
            (595, 85, true),
            (619, 79, true),
            (629, 72, true),
            (645, 74, true),
            (657, 78, true),
            (676, 72, true),
            (693, 87, true),
            (607, 98, false),
            (635, 66, false),
            (664, 98, false),
        ];
        if !title.into_iter().all(|(x, y, on)| {
            pixels
                .absolute(x, y)
                .is_some_and(|[r, g, b]| (r.max(g).max(b) >= 220) == on)
        }) {
            return None;
        }
        let line = |y| {
            let mark = mark_symbol(pixels, 538, y, None)?;
            if mark != Some(MarkFamily::Light) {
                return Some(mark);
            }
            let colors = [-10, 0, 10]
                .map(|dy| pixels.absolute(538, y + dy))
                .into_iter()
                .collect::<Option<Vec<_>>>()?;
            if colors
                .iter()
                .filter(|&&[r, g, _]| r >= 210 && g >= 190)
                .count()
                >= 2
            {
                return Some(mark);
            }
            colors
                .iter()
                .all(|&[r, g, b]| r.max(g).max(b) <= 150)
                .then_some(None)
        };
        return Some([line(257)?, line(300)?]);
    }
    Some([
        mark_symbol(pixels, 510, 342, Some((210, 297)))?,
        mark_symbol(pixels, 510, 438, Some((210, 334)))?,
    ])
}

#[cfg(test)]
mod mask_layout_tests {
    use super::*;
    use crate::{FRAME_BYTES, Rotation};

    #[test]
    fn s53_memory_refresh_needs_one_bright_aligned_icon() {
        let read = |shifts: [usize; 3], whites: [u8; 3]| {
            let mut rgba = vec![0; FRAME_BYTES];
            for (((x, y), shift), white) in [(195, 602), (195, 583), (187, 591)]
                .into_iter()
                .zip(shifts)
                .zip(whites)
            {
                let i = ((y - shift) * 1280 + x + 322) * 4;
                rgba[i..i + 3].fill(white);
            }
            let frame = RgbaFrame::new(rgba).unwrap();
            memory_refresh(frame.view(Rotation::Normal, None), 322)
        };
        assert_eq!(read([0; 3], [212, 230, 212]), Some(true));
        assert_eq!(read([1; 3], [212, 230, 212]), Some(true));
        assert_eq!(read([0, 1, 0], [240; 3]), Some(false));
        assert_eq!(read([1; 3], [211, 240, 240]), Some(false));
        assert_eq!(read([1; 3], [229; 3]), Some(false));
    }

    #[test]
    fn s52_memory_selection_requires_both_edges_on_one_card() {
        let read = |page, edges: &[(usize, usize, i32)]| {
            let mut rgba = vec![0; FRAME_BYTES];
            for &(center, y, direction) in edges {
                for x in [center - 70, center + 70] {
                    for (row, color) in [
                        (y, [250, 234, 112]),
                        ((y as i32 + direction * 3) as usize, [221, 135, 35]),
                    ] {
                        let i = (row * 1280 + x) * 4;
                        rgba[i..i + 3].copy_from_slice(&color);
                    }
                }
            }
            let frame = RgbaFrame::new(rgba).unwrap();
            selected_card(frame.view(Rotation::Normal, None), page).0
        };
        let page = PageId::MemoryOffer;
        for dy in -2..=2 {
            let edges = [
                (640, (137 + dy) as usize, -1),
                (640, (562 + dy) as usize, 1),
            ];
            assert_eq!(read(page, &edges), Some(640), "dy={dy}");
        }
        assert_eq!(read(page, &[]), None);
        assert_eq!(read(page, &[(640, 139, -1), (318, 564, 1)]), None);
        assert_eq!(read(page, &[(640, 139, -1), (640, 560, 1)]), None);
        assert_eq!(
            read(
                page,
                &[(640, 139, -1), (640, 564, 1), (318, 137, -1), (318, 562, 1)]
            ),
            None
        );
    }

    #[test]
    #[ignore = "requires the local CN engraving offer sequence"]
    fn engraving_remaining_requires_visible_fraction() {
        let root = std::path::PathBuf::from(std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").unwrap())
            .join("checks/evidence/679ae08e91cd/s3-material-collection/class-mark-1794806698");
        for (name, n) in [
            ("initial-umbra17", 3),
            ("r1-lux12", 2),
            ("r2-umbra05", 1),
            ("guardian-lux01", 0),
        ] {
            let image = image::open(root.join(format!("{name}.png")))
                .unwrap()
                .into_rgba8();
            let frame = RgbaFrame::new(image.into_raw()).unwrap();
            let view = |exclusion| frame.view(Rotation::Normal, exclusion);
            assert_eq!(engraving_refresh_remaining(view(None)), Some(n), "{name}");
            assert_eq!(
                engraving_refresh_remaining(view(Some(Rect {
                    x: 1170,
                    y: 481,
                    w: 2,
                    h: 2
                }))),
                None
            );
        }
    }

    #[test]
    #[ignore = "requires the local CN two-card board and runtime assets"]
    fn two_cards_without_ocr_still_require_portrait_ownership() {
        use crate::{Session, StubOcr};
        use sugar_core::power_handlers::MaskPortraits;
        let assets = Assets::load_runtime(std::env::var_os("SUGAR_AUDIT_ASSETS").unwrap()).unwrap();
        let read = Recognizer::new(&assets, None).unwrap();
        let vision = PowerDetector::compile(&assets).unwrap();
        let config = Config {
            season: Some(3),
            farming_mode: true,
            ..Config::default()
        };
        let path = std::path::PathBuf::from(std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").unwrap())
            .join("checks/evidence/679ae08e91cd/s3-material-collection/hunter-skill03-1794816564/before.png");
        let frame = RgbaFrame::new(image::open(path).unwrap().into_rgba8().into_raw()).unwrap();
        let page = read.read(
            &frame,
            &mut Session::default(),
            &config,
            &StubOcr::default(),
        );
        assert_eq!(page.frame.page_id, PageId::MaskOffer.raw());
        let mask = vision
            .read(&read, &frame, &page, &config, Some(GoalActor::Middle))
            .mask;
        assert!(matches!(mask.portraits, Some(MaskPortraits::Two(_))));
        assert!(mask.body_name.is_none());
        assert_eq!(
            mask.two_card_bodies.unwrap().map(|(center, _)| center),
            [477, 847]
        );
    }

    #[test]
    #[ignore = "requires the CN screenshots in the adjacent read-only AScript repository"]
    fn mask_reward_counts_are_read_even_when_the_refresh_icon_is_obscured() {
        use crate::{Session, StubOcr};
        use std::path::Path;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = std::env::var_os("SUGAR_AUDIT_ASSETS")
            .map_or_else(
                || Assets::load_pinned(root.join(".baseline/ascript/res/runtime-data.zip")),
                Assets::load_runtime,
            )
            .unwrap();
        let read = Recognizer::new(&assets, None).unwrap();
        let vision = PowerDetector::compile(&assets).unwrap();
        let config = Config {
            locale: Some("zh-CN".into()),
            season: Some(3),
            farming_mode: true,
        };
        let sources = std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| root.join("../asscript"))
            .join("assets/素材库/原图");
        let cn = "国服/简体/赛季/回荡在银河中的歌声/面具本体";
        for (filename, expected) in [
            (format!("{cn}/面具候选_de9a9294f4acc759.png"), 0),
            ("面具/S3/面具本体/面具本体_13_0b3fca55924e.png".into(), 1),
            (format!("{cn}/面具候选_2deb577380ba2bdc.png"), 2),
            (format!("{cn}/面具候选_22bf1649c08877c1.png"), 3),
        ] {
            let mut image = image::open(sources.join(filename)).unwrap().into_rgba8();
            for y in 655..=681 {
                for x in 172..=207 {
                    image.put_pixel(x, y, image::Rgba([42, 42, 42, 255]));
                }
            }
            let frame = RgbaFrame::new(image.into_raw()).unwrap();
            assert_eq!(
                vision.group(frame.view(Rotation::Normal, None), "maskRefresh"),
                Some(false)
            );
            let page = read.read(
                &frame,
                &mut Session::default(),
                &config,
                &StubOcr::default(),
            );
            assert_eq!(page.frame.page_id, PageId::MaskOffer.raw());
            let evidence = vision.read(&read, &frame, &page, &config, Some(GoalActor::Top));
            assert_eq!(
                evidence.mask.refresh_counter,
                Some(MaskCounter::Count(expected))
            );
            assert_eq!(evidence.mask.refresh_available, Some(expected > 0));
        }
    }

    #[test]
    #[ignore = "requires the local OCR catalog with mask families"]
    fn latest_mask_receipt_binds_only_to_the_visible_slot_and_family() {
        use MarkFamily::{Dark, Light};
        let slots = [Some(Light), Some(Dark)];
        let [old, latest] = latest_mask_receipt(slots, |family| {
            assert_eq!(family, Dark);
            Some("暗三启动".into())
        });
        assert!(old.is_none());
        assert_eq!(latest.unwrap().known_name.as_str(), "暗三启动");
        assert_eq!(
            latest_mask_receipt(slots, |_| Some("光之庇佑".into())),
            [None, None]
        );
        let [first, second] = latest_mask_receipt([Some(Light), None], |_| Some("光之庇佑".into()));
        assert_eq!(first.unwrap().known_name.as_str(), "光之庇佑");
        assert!(second.is_none());
    }

    #[test]
    fn mask_crop_follows_both_visible_layouts_and_respects_exclusion() {
        for centers in [&MASK_THREE[..], &MASK_TWO[..]] {
            let mut rgba = vec![0; FRAME_BYTES];
            for &x in centers {
                for corner in [x - 114, x + 114] {
                    for top in [MASK_EDGES.0, MASK_EDGES.1 - 7] {
                        for y in top..top + 5 {
                            for x in corner - 2..corner + 3 {
                                let index = ((y * 1280 + x) * 4) as usize;
                                rgba[index..index + 4].fill(230);
                            }
                        }
                    }
                }
            }
            let frame = RgbaFrame::new(rgba).unwrap();
            assert_eq!(
                mask_card_centers(frame.view(Rotation::Normal, None)),
                Some(centers)
            );
            assert_eq!(mask_body_area(centers[0]).h, 140);
            let blocked = Rect {
                x: centers[0] - 120,
                y: MASK_EDGES.0 - 2,
                w: 18,
                h: 11,
            };
            assert!(mask_card_centers(frame.view(Rotation::Normal, Some(blocked))).is_none());
        }
    }

    #[test]
    fn memory_refresh_accepts_one_pixel_horizontal_shift_and_rejects_disabled() {
        let mut rgba = vec![0; FRAME_BYTES];
        // Active slot 0 icon shifted +1 px horizontally (as on TW 1080p->720p).
        for (x, y) in [(196, 602), (196, 583), (188, 591)] {
            let index = (y * 1280 + x) * 4;
            rgba[index..index + 3].copy_from_slice(&[244, 244, 244]);
        }
        // Exhausted slot 1 icon dimmed below threshold at (195, 583).
        for ((x, y), rgb) in [
            ((195 + 322, 602), [217, 217, 211]),
            ((195 + 322, 583), [184, 168, 140]),
            ((187 + 322, 591), [213, 213, 211]),
        ] {
            let index = (y * 1280 + x) * 4;
            rgba[index..index + 3].copy_from_slice(&rgb);
        }
        let frame = RgbaFrame::new(rgba).unwrap();
        let pixels = frame.view(Rotation::Normal, None);
        assert_eq!(memory_refresh(pixels, 0), Some(true));
        assert_eq!(memory_refresh(pixels, 322), Some(false));
    }

    #[test]
    fn memory_glyph_isolates_rare_blue_and_mythic_purple_stroke_cores() {
        let mut rgba = vec![0; FRAME_BYTES];
        let area = Rect {
            x: 570,
            y: 160,
            w: 40,
            h: 20,
        };
        // Fill with neon-blue glow halo (g <= 165) and a 6x6 cyan-white letter core.
        for y in area.y..area.y + area.h {
            for x in area.x..area.x + area.w {
                let index = ((y * 1280 + x) * 4) as usize;
                rgba[index..index + 3].copy_from_slice(&[27, 64, 249]);
            }
        }
        for y in area.y + 4..area.y + 10 {
            for x in area.x + 5..area.x + 11 {
                let index = ((y * 1280 + x) * 4) as usize;
                rgba[index..index + 3].copy_from_slice(&[139, 232, 255]);
            }
        }
        let frame = RgbaFrame::new(rgba).unwrap();
        let pixels = frame.view(Rotation::Normal, None);
        assert_eq!(
            memory_glyph(pixels, area, MemoryInk::White)
                .map_or(0, |glyph| glyph.ink_count()),
            0
        );
        let blue = memory_glyph(pixels, area, MemoryInk::Blue).expect("blue core glyph");
        assert_eq!((blue.w, blue.h, blue.ink_count()), (6, 6, 36));
    }
}
