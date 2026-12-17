use crate::{
    Config, OcrProvider, OcrSite, Pixels, Recognition, Recognizer, Rect, RgbaFrame, entry_ocr,
};
use serde_json::Value;
use sugar_assets::Assets;
use sugar_core::{
    PageId,
    entry::{EntryEvidence, TeamMode},
};

#[derive(Debug)]
pub(crate) struct EntryDetector {
    season_rows: [Vec<[i32; 6]>; 11],
    storage_box: Option<Rect>,
    storage_white: Vec<u8>,
    storage_red: Vec<u8>,
}

pub(crate) fn ocr_difficulty_rows(
    pixels: Pixels<'_>,
    provider: &dyn OcrProvider,
) -> [Option<Vec<u16>>; 11] {
    let mut result = std::array::from_fn(|_| Some(Vec::new()));
    let white = |x, y| {
        pixels
            .absolute(x, y)
            .is_some_and(|rgb| rgb.into_iter().all(|v| v >= 228))
    };
    let mut centers = (140..=585).filter(|&y| {
        [38, 40, 42].into_iter().all(|x| white(x, y))
            && [82, 90, 100]
                .into_iter()
                .filter(|&x| white(x, y - 12) || white(x, y + 12))
                .count()
                >= 2
    });
    let Some(first) = centers.next() else {
        return result;
    };
    let mut last = first;
    for y in centers {
        if y > last + 1 {
            return result;
        }
        last = y;
    }
    let y = (first + last) / 2;
    let area = Rect {
        x: 75,
        y: y - 15,
        w: 34,
        h: 30,
    };
    if let Some(text) = entry_ocr::line(pixels, provider, OcrSite::Difficulty, area)
        && let Some(index) = difficulty_index(&text)
    {
        result[index] = Some(vec![y as u16]);
    }
    result
}

fn detect_storage_ocr(pixels: Pixels<'_>, ocr: Option<&dyn OcrProvider>) -> Option<bool> {
    let provider = entry_ocr::for_site(ocr, OcrSite::EntryTitle)?;
    let lines = entry_ocr::lines(
        pixels,
        provider,
        OcrSite::EntryTitle,
        Rect {
            x: 890,
            y: 562,
            w: 375,
            h: 48,
        },
    )?;
    let joined: String = lines
        .iter()
        .map(|line| crate::item_ocr::normalize(&line.text))
        .collect();
    if [
        "无法获得存档资料",
        "无法获取存档资料",
        "无法获得存储数据",
        "无法获取存储数据",
    ]
    .iter()
    .any(|phrase| joined.contains(phrase))
    {
        return Some(false);
    }
    if [
        "存档资料储存上限",
        "存档资料保存上限",
        "存储数据保存上限",
    ]
    .iter()
    .any(|phrase| joined.contains(phrase))
    {
        return Some(true);
    }
    None
}

fn difficulty_index(text: &str) -> Option<usize> {
    const LABELS: [&str; 11] = [
        "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI",
    ];
    const FORMS: [&str; 11] = ["Ⅰ", "Ⅱ", "Ⅲ", "Ⅳ", "Ⅴ", "Ⅵ", "Ⅶ", "Ⅷ", "Ⅸ", "Ⅹ", "Ⅺ"];
    LABELS
        .iter()
        .position(|label| *label == text)
        .or_else(|| FORMS.iter().position(|label| *label == text))
}

impl EntryDetector {
    pub(crate) fn new(assets: &Assets) -> Self {
        let season_rows = std::array::from_fn(|index| {
            assets
                .entry()
                .season
                .get(index)
                .and_then(|row| serde_json::from_value(row["points"].clone()).ok())
                .unwrap_or_default()
        });
        let storage = &assets.private().team_storage;
        let storage_box = storage.get("rect").and_then(|value| {
            let [x, y, w, h] = serde_json::from_value::<[i32; 4]>(value.clone()).ok()?;
            Some(Rect { x, y, w, h })
        });
        let masks = storage.get("patterns").unwrap_or(&Value::Null);
        let bits = |label| {
            masks[label]["mask"]
                .as_str()
                .unwrap_or_default()
                .as_bytes()
                .to_vec()
        };
        Self {
            season_rows,
            storage_box,
            storage_white: bits("white"),
            storage_red: bits("red"),
        }
    }

    fn detect_storage(&self, pixels: Pixels<'_>) -> Option<bool> {
        let area = self.storage_box?;
        let crop = pixels.crop(area)?;
        let count = usize::try_from(area.w.checked_mul(area.h)?).ok()?;
        let matches_ink = |model: &[u8], ink: fn([i32; 3]) -> bool| {
            if model.len() != count || count == 0 {
                return false;
            }
            let allowed = count * 3 / 100;
            let mut missed = 0;
            for (index, &bit) in model.iter().enumerate() {
                let [r, g, b] = crop
                    .rgb(
                        (index % area.w as usize) as i32,
                        (index / area.w as usize) as i32,
                    )
                    .map(i32::from);
                missed += usize::from(ink([r, g, b]) != (bit == b'1'));
                if missed > allowed {
                    return false;
                }
            }
            true
        };
        if matches_ink(&self.storage_red, |[r, g, b]| {
            r >= 140 && r > g + 35 && r > b + 15
        }) {
            return Some(false);
        }
        if matches_ink(&self.storage_white, |[r, g, b]| {
            r.min(g).min(b) >= 145 && r.max(g).max(b) - r.min(g).min(b) <= 50
        }) {
            return Some(true);
        }
        // The normal formation panel draws the same lettering in dark ink on a light background.
        let light_panel = [
            (0, 0),
            (area.w - 1, 0),
            (0, area.h - 1),
            (area.w - 1, area.h - 1),
        ]
        .into_iter()
        .all(|(x, y)| crop.rgb(x, y).into_iter().all(|channel| channel >= 200));
        (light_panel
            && matches_ink(&self.storage_white, |[r, g, b]| {
                r.max(g).max(b) <= 175 && r.max(g).max(b) - r.min(g).min(b) <= 50
            }))
        .then_some(true)
    }

    fn difficulty_rows(&self, pixels: Pixels<'_>) -> [Option<Vec<u16>>; 11] {
        std::array::from_fn(|index| {
            let model = &self.season_rows[index];
            if model.is_empty() {
                return None;
            }
            let mut centers = Vec::new();
            for y in 140..=586 {
                let matched = model
                    .iter()
                    .filter(|&&[x, dy, r, g, b, tolerance]| {
                        pixels.absolute(x, y + dy).is_some_and(|value| {
                            value.into_iter().zip([r, g, b]).all(|(actual, expected)| {
                                (i32::from(actual) - expected).abs() <= tolerance
                            })
                        })
                    })
                    .count();
                if matched * 10 >= model.len() * 9 {
                    centers.push(y as u16);
                }
            }
            Some(centers)
        })
    }
}

impl Recognizer<'_> {
    pub fn entry_evidence(
        &self,
        image: &RgbaFrame,
        config: &Config,
        result: &Recognition,
    ) -> EntryEvidence {
        self.entry_evidence_with_ocr(image, config, result, None)
    }

    pub fn entry_evidence_with_ocr(
        &self,
        image: &RgbaFrame,
        config: &Config,
        result: &Recognition,
        ocr: Option<&dyn OcrProvider>,
    ) -> EntryEvidence {
        let mut out = EntryEvidence::default();
        let observation = &result.frame;
        if !observation.known
            || observation.incomplete
            || observation
                .markers
                .get("networkRetry")
                .and_then(Value::as_bool)
                == Some(true)
        {
            return out;
        }
        let pixels = self.rule_pixels(image, result);
        let mut eval = self.rule_eval(pixels, config);
        match PageId::from_raw(observation.page_id) {
            Some(PageId::Formation) => {
                out.mode = match eval.probe("判据_编队卡厄思模式", &[]) {
                    Some(0) => Some(TeamMode::Normal),
                    Some(1) => Some(TeamMode::Nightmare),
                    _ => None,
                };
                out.mode_phase = eval
                    .probe("判据_编队卡厄思模式相位", &[])
                    .and_then(|value| u8::try_from(value).ok())
                    .filter(|phase| *phase <= 1);
                // The storage icon loses its mode color when storage is unavailable.
                // A visible switch can still tell us which mode needs to be changed.
                if out.mode.is_none()
                    && let Some(phase) = out.mode_phase
                {
                    let right = [1235, 1055][usize::from(phase)];
                    let rows = [30, 34, 38];
                    if rows.into_iter().all(|y| {
                        pixels
                            .absolute(right, y)
                            .is_some_and(|[r, g, b]| r >= 245 && g >= 220 && b >= 245)
                    }) {
                        out.mode = Some(TeamMode::Nightmare);
                    } else if rows.into_iter().all(|y| {
                        pixels
                            .absolute(right, y)
                            .is_some_and(|rgb| rgb.into_iter().all(|v| (185..=225).contains(&v)))
                            && pixels.absolute(right - 48, y).is_some_and(|[r, g, b]| {
                                b.saturating_sub(r) >= 40 && b.saturating_sub(g) >= 60
                            })
                    }) {
                        out.mode = Some(TeamMode::Normal);
                    }
                }
                out.mode_unavailable = observation
                    .markers
                    .get("teamModeUnavailable")
                    .and_then(Value::as_bool)
                    == Some(true);
                out.team_ready = observation
                    .markers
                    .get("teamEntryReady")
                    .and_then(Value::as_bool)
                    == Some(true);
                out.team_storage = self
                    .entry_detector()
                    .detect_storage(pixels)
                    .or_else(|| {
                        self.rule_mask(pixels, "teamStorageWhiteTW", 200, false)
                            .then_some(true)
                    })
                    .or_else(|| detect_storage_ocr(pixels, ocr));
            }
            Some(PageId::NightmarePrompt) => {
                out.nightmare_checked = match eval.probe("判据_噩梦模式不再显示", &[]) {
                    Some(0) => Some(false),
                    Some(1) => Some(true),
                    _ => None,
                };
                out.nightmare_confirm_ready = [(1100, 645), (1160, 640), (1160, 672), (1215, 648)]
                    .into_iter()
                    .all(|(x, y)| {
                        pixels.absolute(x, y).is_some_and(|[red, green, blue]| {
                            red >= 140
                                && blue >= 195
                                && red.saturating_sub(green) >= 35
                                && blue.saturating_sub(green) >= 60
                        })
                    });
            }
            Some(PageId::SeasonList) => {
                out.season_rows = self.entry_detector().difficulty_rows(pixels)
            }
            _ => {}
        }
        out
    }
}
