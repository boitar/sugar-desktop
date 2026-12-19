//! Optional single-line hand OCR. Never called during the baseline scan.
use crate::combat_portraits::CombatPortraits;
use crate::{OcrProvider, OcrResult, OcrSite, Pixels, Rect, item_ocr};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    sync::{Arc, LazyLock},
};
use sugar_core::combat::{BattleHandLabel, CardKind, CardTactic, CombatView};

/// Optional local evidence, never needed by the baseline reader. The index
/// contains name digests, effect classes and original character names.
#[derive(Clone, Debug, Default)]
pub struct CombatGuide {
    tactics: Arc<BTreeMap<String, CardTactic>>,
    owners: Arc<BTreeMap<String, String>>,
    portraits: CombatPortraits,
}

fn local_index<T: serde::de::DeserializeOwned>(
    directory: Option<&Path>,
    file: &str,
) -> BTreeMap<String, T> {
    let Some(file) = directory.and_then(|d| std::fs::File::open(d.join(file)).ok()) else {
        return BTreeMap::new();
    };
    const LIMIT: u64 = 512 * 1024;
    let mut data = Vec::new();
    if !matches!(file.take(LIMIT + 1).read_to_end(&mut data), Ok(n) if n <= LIMIT as usize) {
        return BTreeMap::new();
    }
    serde_json::from_slice(&data).unwrap_or_default()
}

fn card_key(kind: CardKind, name: &str) -> Option<String> {
    let category = match kind {
        CardKind::Attack => "CARD_ATK",
        CardKind::Skill => "CARD_SKILL",
        CardKind::Power => "CARD_POWER",
        CardKind::Unknown | CardKind::Status => return None,
    };
    let mut hash = Sha256::new();
    hash.update(category);
    hash.update([0]);
    hash.update(name.trim());
    Some(format!("{:x}", hash.finalize()))
}

impl CombatGuide {
    pub fn load(directory: Option<&Path>) -> Self {
        Self {
            tactics: Arc::new(local_index(directory, "combat-tactics.json")),
            owners: Arc::new(local_index(directory, "combat-owners.json")),
            portraits: CombatPortraits::load(directory),
        }
    }

    pub(crate) fn has_owners(&self) -> bool {
        !self.owners.is_empty() || !self.portraits.is_empty()
    }

    pub fn has_tactics(&self) -> bool {
        !self.tactics.is_empty()
    }

    pub fn read_hand_labels(
        &self,
        pixels: Pixels<'_>,
        view: &CombatView,
        ocr: Option<&dyn OcrProvider>,
    ) -> [BattleHandLabel; 10] {
        let mut names =
            ocr.map_or_else(Default::default, |ocr| read_combat_names(pixels, view, ocr));
        std::array::from_fn(|slot| {
            let name = names[slot].take();
            let catalog_owner = name
                .as_deref()
                .zip(view.hand[slot])
                .and_then(|(name, card)| card_key(card.kind, name))
                .and_then(|key| self.owners.get(&key))
                .filter(|name| (1..=64).contains(&name.trim().len()))
                .cloned();
            let portrait_owner = view.owner_markers[slot]
                .and_then(|marker| self.portraits.identify(pixels, marker))
                .map(str::to_owned);
            BattleHandLabel {
                name,
                catalog_owner,
                portrait_owner,
            }
        })
    }

    pub(crate) fn annotate(
        &self,
        pixels: Pixels<'_>,
        view: &mut CombatView,
        ocr: Option<&dyn OcrProvider>,
        use_tactics: bool,
    ) -> [BattleHandLabel; 10] {
        if ((self.tactics.is_empty() || !use_tactics) && !self.has_owners())
            || view.enemies.iter().all(Option::is_none)
            || view.ap.is_none()
            || view.enemy_counts.contains(&Some(0))
        {
            return Default::default();
        }
        let labels = self.read_hand_labels(pixels, view, ocr);
        if use_tactics {
            for (i, label) in labels.iter().enumerate() {
                view.tactics[i] = label
                    .name
                    .as_deref()
                    .zip(view.hand[i])
                    .and_then(|(name, card)| card_key(card.kind, name))
                    .and_then(|key| self.tactics.get(&key).copied())
                    .unwrap_or_default();
            }
        }
        labels
    }
}

type Names = BTreeMap<String, Option<&'static str>>;
static NAMES: LazyLock<Names> =
    LazyLock::new(|| index(item_ocr::card_names().iter().map(String::as_str)));

fn index(labels: impl IntoIterator<Item = &'static str>) -> Names {
    let mut names = Names::new();
    for name in labels {
        names
            .entry(item_ocr::normalize(name))
            .and_modify(|old| {
                if *old != Some(name) {
                    *old = None;
                }
            })
            .or_insert(Some(name));
    }
    names
}

fn lookup(labels: &Names, raw: &str, width: i32) -> Option<&'static str> {
    let key = item_ocr::normalize(raw);
    let n = key.chars().count() as i32;
    if n < 2 || n * 10 > width {
        return None;
    }
    let entry = (*labels.get(&key)?)?;
    // Example: 观察 is also a card. It must not be returned when another
    // card hides 游戏 in 观察游戏. A matching prefix right at the edge is
    // inconclusive. Sorted keys put all longer completions directly after it.
    if n * 12 + 14 > width
        && labels
            .range(key.clone()..)
            .nth(1)
            .is_some_and(|(next, _)| next.starts_with(&key))
    {
        return None;
    }
    Some(entry)
}

fn read_line(pixels: Pixels<'_>, ocr: &dyn OcrProvider, area: Rect) -> Option<String> {
    let OcrResult::Text(lines) = ocr.recognize(OcrSite::ItemTitle, pixels.crop(area)?)? else {
        return None;
    };
    let [line] = lines.as_slice() else {
        return None;
    };
    lookup(&NAMES, &line.text, area.w).map(str::to_owned)
}

/// Return only unique mainland card names from the same frame as this view.
/// No whole-frame detector or guesses from the neighbouring card. An
/// unresolved slot, missing local catalog or inactive OCR stays empty.
pub fn read_combat_names(
    pixels: Pixels<'_>,
    view: &CombatView,
    ocr: &dyn OcrProvider,
) -> [Option<String>; 10] {
    let mut names: [Option<String>; 10] = Default::default();
    if view.end_turn.is_none() || !ocr.supports(OcrSite::ItemTitle) || NAMES.is_empty() {
        return names;
    }
    let Some(count @ 1..=10) = view.hand_count else {
        return names;
    };
    for (slot, card) in view.hand.iter().take(count as usize).enumerate() {
        let Some(card) = card else {
            continue;
        };
        if card.identity == 0 || matches!(card.kind, CardKind::Unknown | CardKind::Status) {
            continue;
        }
        let [x, y] = card.point.0.map(i32::from);
        // Width to the next card edge, accounting for overlap. The last
        // card is unobstructed. Tilt follows the fan around its centre.
        let limit = if slot + 1 == usize::from(count) {
            102
        } else {
            match count {
                1..=5 => 104,
                6 => 81,
                7 => 65,
                8 => 53,
                9 => 40,
                _ => 34,
            }
        };
        let area = |dx, dy, w, h| Rect {
            x: x + dx,
            y: y + dy + (x - 610) * w / 6000,
            w,
            h,
        };
        let primary = area(-4, -57, limit.min(76), 17);
        names[slot] = read_line(pixels, ocr, primary).or_else(|| {
            // One wider retry for a long title or a slanted edge. Never
            // borrow characters from a dense, overlapping hand.
            if limit < 65 {
                return None;
            }
            let full = if x < 610 {
                area(-3, -56, limit, 17)
            } else {
                area(-6, -56, limit, 16)
            };
            read_line(pixels, ocr, full)
        });
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_aliases_collisions_and_clipped_prefixes() {
        let labels = index(["观察", "观察游戏", "剑华：明", "卡甲", "卡 甲"]);
        assert_eq!(lookup(&labels, " 剑华: 明 ", 76), Some("剑华：明"));
        assert_eq!(lookup(&labels, "观察游戏", 53), Some("观察游戏"));
        assert_eq!(lookup(&labels, "观察", 76), Some("观察"));
        assert_eq!(lookup(&labels, "观察", 34), None);
        assert_eq!(lookup(&labels, "观察遊", 76), None);
        assert_eq!(lookup(&labels, "卡甲", 76), None);
        assert_eq!(lookup(&Names::new(), "观察", 76), None);
    }
}
