//! Mainland sortie uses its own screen vocabulary. Aside from the home shortcut
//! and verified difficulty chevrons, controls require localized OCR boxes.
use crate::{OcrLine, OcrProvider, OcrSite, Pixels, Rect, Rotation, entry_ocr};
use sugar_core::{
    LogicalPoint, PageId,
    sortie::{ENTRY_AETHER, SortieConfig, SortieEvidence, SortiePanel},
};

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    w: 1280,
    h: 720,
};
const FORMATION_ENTER_CROP: Rect = Rect {
    x: 845,
    y: 620,
    w: 420,
    h: 85,
};
const SUMMARY_HEADER_CROP: Rect = Rect {
    x: 0,
    y: 0,
    w: 660,
    h: 235,
};
const SUMMARY_CONFIRM_CROP: Rect = Rect {
    x: 990,
    y: 625,
    w: 280,
    h: 90,
};

pub fn read(
    pixels: Pixels<'_>,
    page: PageId,
    ocr: Option<&dyn OcrProvider>,
    config: SortieConfig,
) -> SortieEvidence {
    use PageId::*;
    if !config.enabled
        || !matches!(
            page,
            Home | HomeAlternate
                | Sortie
                | Unknown
                | Formation
                | ExplorationResult
                | PowerNotice
                | Confirmation
                | NetworkDialog
                | Settlement
                | CharacterFlash
                | CharacterCopy
        )
    {
        return SortieEvidence::default();
    }
    let mut evidence = SortieEvidence {
        rotation: Some(match pixels.rotation {
            Rotation::Normal => sugar_core::Rotation::Normal,
            Rotation::Reversed => sugar_core::Rotation::Reversed,
        }),
        ..SortieEvidence::default()
    };
    let Some(provider) = entry_ocr::for_site(ocr, OcrSite::EntryList) else {
        if matches!(page, Home | HomeAlternate | Sortie | Formation) {
            evidence.panel = SortiePanel::Unavailable;
        }
        return evidence;
    };
    if page == Home && home_shortcut(pixels) {
        evidence.panel = SortiePanel::Home;
        evidence.button = Some(LogicalPoint::new(1150, 192));
        return evidence;
    }
    // The full-squad run Summary screen lists 15–40+ card names in the middle
    // band; full-screen 1280x720 OCR routinely exceeds the 1500 ms budget.
    // When the unique `[Share] [Confirm]` footer is visible on Unknown, scan
    // only the top-left stats header and the bottom-right confirm button.
    if page == Unknown
        && summary_layout(pixels)
        && try_fast_summary(pixels, page, config, provider, &mut evidence)
    {
        return evidence;
    }
    let inspect = |pixels, view: &mut SortieEvidence| {
        if let Some(lines) = entry_ocr::lines(pixels, provider, OcrSite::EntryList, SCREEN) {
            let labels: Vec<_> = lines
                .into_iter()
                .map(|line| Label::read(line, pixels))
                .collect();
            classify(pixels, &labels, page, config, provider, view);
        }
    };
    inspect(pixels, &mut evidence);
    // The legacy flash/copy probe can pick the opposite orientation on a dark
    // popup. Only restore a fresh, explicit blocker there, never an action.
    if evidence.panel == SortiePanel::Absent
        && matches!(page, Unknown | CharacterFlash | CharacterCopy)
        && pixels.rotation == Rotation::Reversed
    {
        let mut upright = pixels;
        upright.rotation = Rotation::Normal;
        inspect(upright, &mut evidence);
        if evidence.panel != SortiePanel::Absent {
            evidence.rotation = Some(sugar_core::Rotation::Normal);
        }
    }
    evidence
}

fn home_shortcut(pixels: Pixels<'_>) -> bool {
    // Check the two characters, orbit icon and dark gaps independently.
    // A white transition or an opened menu over the button must not pass.
    let bright = |points: &[(i32, i32)]| {
        points
            .iter()
            .filter(|&&(x, y)| {
                pixels
                    .absolute(x, y)
                    .is_some_and(|rgb| rgb.into_iter().all(|v| v > 182))
            })
            .count()
    };
    bright(&[
        (1133, 186),
        (1139, 184),
        (1146, 186),
        (1137, 190),
        (1140, 196),
        (1147, 195),
        (1155, 185),
        (1161, 184),
        (1162, 194),
        (1168, 191),
        (1155, 196),
        (1167, 195),
    ]) >= 11
        && bright(&[
            (1206, 184),
            (1215, 181),
            (1225, 186),
            (1229, 197),
            (1216, 187),
            (1217, 204),
            (1201, 195),
            (1211, 210),
            (1228, 207),
            (1222, 209),
        ]) >= 9
        && [
            (1137, 186),
            (1143, 195),
            (1158, 188),
            (1169, 195),
            (1212, 194),
            (1221, 193),
            (1224, 201),
        ]
        .into_iter()
        .all(|(x, y)| {
            pixels
                .absolute(x, y)
                .is_some_and(|rgb| rgb.into_iter().all(|v| v < 140))
        })
}

#[derive(Clone)]
struct Label {
    text: String,
    point: Option<LogicalPoint>,
    active: bool,
}

impl Label {
    fn read(line: OcrLine, pixels: Pixels<'_>) -> Self {
        let text: String = entry_ocr::normalize(&line.text)
            .replace(['。', '?', '!', '，', ','], "")
            .chars()
            .map(crate::item_ocr::simplified_char)
            .collect();
        let (point, active) = line
            .rect
            .and_then(|rect| control(pixels, rect))
            .map_or((None, false), |(point, active)| (Some(point), active));
        Self {
            text,
            point,
            active,
        }
    }

    fn level(&self) -> Option<u8> {
        let upper = self.text.to_ascii_uppercase();
        let label = upper.strip_prefix("出击:").unwrap_or(&upper);
        let label = label
            .strip_suffix("[硬核]")
            .or_else(|| label.strip_suffix("[极限]"))
            .or_else(|| label.strip_suffix("【极限】"))
            .unwrap_or(label);
        let digits = label
            .strip_prefix("LV.")
            .or_else(|| label.strip_prefix("LV"))?;
        match digits {
            "40" => Some(40),
            "50" => Some(50),
            "60" => Some(60),
            "65" => Some(65),
            "80" => Some(80),
            _ => None,
        }
    }
}

fn control(pixels: Pixels<'_>, [l, t, r, b]: [f64; 4]) -> Option<(LogicalPoint, bool)> {
    if ![l, t, r, b].into_iter().all(f64::is_finite)
        || l < 5.
        || r > 1275.
        || t < 2.
        || b > 718.
        || !(14. ..=450.).contains(&(r - l))
        || !(10. ..=72.).contains(&(b - t))
    {
        return None;
    }
    let (x, y) = (
        ((l + r) * 0.5).round() as i32,
        ((t + b) * 0.5).round() as i32,
    );
    let mut bright = 0;
    let mut ink = 0;
    let mut color = 0;
    let mut count = 0;
    for j in (t as i32..b as i32).step_by(2) {
        for i in (l as i32..r as i32).step_by(2) {
            let [red, green, blue] = pixels.absolute(i, j)?;
            count += 1;
            bright += i32::from(red.min(green).min(blue) >= 176);
            ink += i32::from(red.max(green).max(blue) < 135);
            color += i32::from(
                red >= 180 && green >= 78 && blue.saturating_add(52) < red
                    || blue >= 160 && green >= 95 && red.saturating_add(42) < blue
                    || red >= 135
                        && blue >= 110
                        && green.saturating_add(60) < red
                        && green.saturating_add(40) < blue
                    || green >= 148 && red.saturating_add(55) < green && blue >= 90,
            );
        }
    }
    if bright < 4 || bright * 100 < count * 3 || bright > count - 4 {
        return None;
    }
    // A bare level label can be selected from a list. Primary actions require
    // a coloured surface or dark/coloured lettering on a bright, enabled surface.
    let active = color * 5 >= count || (bright * 2 > count && (ink + color) * 25 > count);
    Some((LogicalPoint::new(x as u16, y as u16), active))
}

// The mainland lobby shows one central level and two diagonal strokes per
// available direction. At the first/last level there's only one arrow.
// Check both wings, the gap and the inner triangle edge; do not infer a
// tappable control from the current level or an expected pixel position.
fn carousel_arrow(pixels: Pixels<'_>, right: bool) -> Option<LogicalPoint> {
    let (start, dir) = if right { (885, -1) } else { (355, 1) };
    let light = |x, y| pixels.absolute(x, y).map_or(0, |[r, g, b]| r.min(g).min(b));
    for y in 348..379 {
        for x in start..start + 40 {
            if light(x, y) < 175 {
                continue;
            }
            let along = |dx, dy, threshold| {
                (-2..=2).any(|slop| light(x + dir * (dx + slop), y + dy) >= threshold)
            };
            if [-1, 1].into_iter().all(|wing| {
                [6, 13, 20, 27, 33]
                    .into_iter()
                    .all(|d| along(d, wing * d, 175))
                    && [8, 19, 28]
                        .into_iter()
                        .all(|d| light(x + dir * (d + 10), y + wing * d) < 150)
                    && along(38, wing * 8, 130)
            }) {
                return Some(LogicalPoint::new((x + dir * 18) as u16, y as u16));
            }
        }
    }
    None
}

fn lobby_enter(pixels: Pixels<'_>, point: LogicalPoint) -> bool {
    let [x, y] = point.0;
    if !(575..=705).contains(&x) || !(600..=700).contains(&y) {
        return false;
    }
    // The grey locked button has a bright lock on a dark disk at its right.
    // Its center can be bright too when background animation shines through.
    let mut bright = 0;
    let mut dark = 0;
    for dy in -14..=14 {
        for dx in 145..=178 {
            if let Some([r, g, b]) = pixels.absolute(i32::from(x) + dx, i32::from(y) + dy) {
                bright += i32::from(r.min(g).min(b) >= 166);
                dark += i32::from(r.max(g).max(b) <= 105);
            }
        }
    }
    bright < 15 || dark < 100
}

fn variables_enter_active(pixels: Pixels<'_>, enter: LogicalPoint) -> bool {
    let [x, y] = enter.0;
    if x < 1050 || y < 600 {
        return false;
    }
    let mut violet = 0;
    let mut total = 0;
    for dy in (-14..=14).step_by(2) {
        for dx in (-220..=-45).step_by(4) {
            if let Some([r, g, b]) = pixels.absolute(i32::from(x) + dx, i32::from(y) + dy) {
                total += 1;
                if b >= 65 && b >= g.saturating_add(10) && r >= g.saturating_add(4) {
                    violet += 1;
                }
            }
        }
    }
    total >= 100 && violet * 2 >= total
}

fn summary_layout(pixels: Pixels<'_>) -> bool {
    let mut orange = 0;
    let mut total = 0;
    for y in (652..=680).step_by(2) {
        for x in (1005..=1235).step_by(4) {
            if let Some([r, g, b]) = pixels.absolute(x, y) {
                total += 1;
                if r >= 180 && g >= 78 && b.saturating_add(52) < r {
                    orange += 1;
                }
            }
        }
    }
    let active_pill = variables_enter_active(pixels, LogicalPoint::new(1185, 666))
        || (total >= 100 && orange * 2 >= total);
    if !active_pill {
        return false;
    }
    let mut share_bright = 0;
    let mut share_colored = 0;
    for y in 646..=682 {
        for x in 934..=970 {
            if let Some([r, g, b]) = pixels.absolute(x, y) {
                if r.min(g).min(b) >= 205 {
                    share_bright += 1;
                } else if r >= 180 && g >= 78 && b.saturating_add(52) < r {
                    share_colored += 1;
                }
            }
        }
    }
    if !(120..=700).contains(&share_bright) || share_colored > 20 {
        return false;
    }
    // Reject adjacent left-hand buttons such as Formation's `進入` (x≈921) or
    // Result's `出擊紀錄` (x≈912): Summary has empty footer space left of the share icon.
    let mut left_bright = 0;
    for y in 648..=680 {
        for x in 870..=920 {
            if let Some([r, g, b]) = pixels.absolute(x, y)
                && r.min(g).min(b) >= 205
            {
                left_bright += 1;
            }
        }
    }
    left_bright < 15
}

fn try_fast_summary(
    pixels: Pixels<'_>,
    page: PageId,
    config: SortieConfig,
    provider: &dyn OcrProvider,
    view: &mut SortieEvidence,
) -> bool {
    let Some(confirm_provider) = entry_ocr::for_site(Some(provider), OcrSite::SortieEnterButton)
    else {
        return false;
    };
    let Some(header_lines) =
        entry_ocr::lines(pixels, provider, OcrSite::EntryList, SUMMARY_HEADER_CROP)
    else {
        return false;
    };
    let Some(confirm_lines) = entry_ocr::lines(
        pixels,
        confirm_provider,
        OcrSite::SortieEnterButton,
        SUMMARY_CONFIRM_CROP,
    ) else {
        return false;
    };
    let mut labels: Vec<Label> = header_lines
        .into_iter()
        .map(|line| Label::read(line, pixels))
        .collect();
    for mut line in confirm_lines {
        if let Some([l, t, r, b]) = line.rect {
            let (ox, oy) = (
                f64::from(SUMMARY_CONFIRM_CROP.x),
                f64::from(SUMMARY_CONFIRM_CROP.y),
            );
            line.rect = Some([l + ox, t + oy, r + ox, b + oy]);
        }
        labels.push(Label::read(line, pixels));
    }
    let mut probe = SortieEvidence {
        rotation: view.rotation,
        ..SortieEvidence::default()
    };
    classify(pixels, &labels, page, config, provider, &mut probe);
    if probe.panel == SortiePanel::Payment
        || (probe.panel == SortiePanel::Summary && probe.button.is_some())
    {
        *view = probe;
        true
    } else {
        false
    }
}

fn formation_enter_active(pixels: Pixels<'_>, enter: LogicalPoint) -> bool {
    let [x, y] = enter.0;
    if x < 825 || y < 510 {
        return false;
    }
    let mut violet = 0;
    let mut total = 0;
    for dy in (-14..=14).step_by(2) {
        for dx in (45..=210).step_by(4) {
            if let Some([r, g, b]) = pixels.absolute(i32::from(x) + dx, i32::from(y) + dy) {
                total += 1;
                if b >= 70 && b >= g.saturating_add(14) && r >= g.saturating_add(4) {
                    violet += 1;
                }
            }
        }
    }
    total >= 100 && violet * 2 >= total
}

fn aether_canister_icon(pixels: Pixels<'_>, cost: LogicalPoint) -> bool {
    let [x, y] = cost.0;
    if x < 900 || y < 510 {
        return false;
    }
    let mut cyan = 0;
    let mut violet = 0;
    for dy in -18..=18 {
        for dx in -68..=-16 {
            if let Some([r, g, b]) = pixels.absolute(i32::from(x) + dx, i32::from(y) + dy) {
                cyan += i32::from(b >= 150 && g >= 140 && r <= 145);
                violet += i32::from(b >= 150 && r >= 130 && g <= 135);
            }
        }
    }
    cyan >= 8 && violet >= 8
}

fn classify(
    pixels: Pixels<'_>,
    labels: &[Label],
    page: PageId,
    config: SortieConfig,
    provider: &dyn OcrProvider,
    view: &mut SortieEvidence,
) {
    use SortiePanel::*;
    let has = |text: &str| labels.iter().any(|line| line.text == text);
    let unique = |names: &[&str]| {
        let mut found = labels
            .iter()
            .filter(|label| names.contains(&label.text.as_str()));
        found.next().filter(|_| found.next().is_none())
    };
    let button = |names: &[&str]| {
        unique(names)
            .filter(|label| label.active)
            .and_then(|label| label.point)
    };
    let joined = labels
        .iter()
        .map(|line| line.text.as_str())
        .collect::<String>();
    let any = |keys: &[&str]| keys.iter().any(|key| joined.contains(key));

    // Mid-run boss settlement (`結算`) lists an optional extra-loot row
    // ("消耗1個理性兌換獎勵") alongside `繼續進行` and `暫時返回`. Leaving via
    // `繼續進行` never spends rationality, so do not hijack `Settlement` as `Payment`.
    if has("结算") && has("额外战利品") && has("继续进行") && !has("确认") {
        return;
    }

    if any(&[
        "理性不足",
        "理性兑换奖励",
        "额外消耗",
        "消耗以太",
        "消耗埃忒耳",
        "水晶",
        "购买以太",
        "购买埃忒耳",
        "理性继续",
        "兑换奖励",
        "购买理性",
    ]) || (any(&["消耗", "兑换", "购买", "支付", "补充"])
        && any(&["出击", "理性", "以太", "埃忒耳", "水晶"]))
    {
        view.panel = Payment;
        return;
    }
    if any(&[
        "会合的主战员",
        "会合的战斗员",
        "加入的战斗员",
        "发送会合讯号",
        "发送会合信号",
        "战斗员中1名加入",
        "主战员中1名加入",
        "出击可能会难以进行",
        "难以顺利出击",
    ]) || ((joined.contains("请选择主战员") || joined.contains("请选择战斗员"))
        && (page == PageId::Formation || joined.contains("出击")))
    {
        view.panel = ChooseMember;
        return;
    }
    if any(&[
        "无法出击",
        "不足无法进入",
        "查看出击记录",
        "查看出击纪录",
        "硬核模式说明",
        "极限模式说明",
        "出击的详细结果",
    ]) || (has("变数列表") && !any(&["危险变数", "危险变量"]))
    {
        view.panel = Unavailable;
        return;
    }
    if matches!(page, PageId::CharacterFlash | PageId::CharacterCopy) {
        return;
    }
    if !matches!(page, PageId::Confirmation | PageId::NetworkDialog)
        && has("极限模式")
        && any(&[
            "已启用",
            "致命攻击",
            "危险的未知区域",
            "高危怪物激增",
            "卡厄思核心决战",
            "周内不再显示",
        ])
    {
        view.panel = ExtremeConfirm;
        view.button = button(&["确认"])
            .filter(|p| p.0[0] >= 1000 && p.0[1] >= 600)
            .or_else(|| {
                unique(&["确认"])
                    .and_then(|label| label.point)
                    .filter(|&p| variables_enter_active(pixels, p))
            });
        return;
    }
    if !matches!(page, PageId::Confirmation | PageId::NetworkDialog)
        && (has("探险结果") || has("探索结果"))
        && (has("出击记录")
            || has("出击纪录")
            || (has("最终分数") && any(&["难度及惩罚加成", "区域进行分数", "总计分数"])))
    {
        view.panel = match (has("完成"), has("失败")) {
            (true, false) => Won,
            (false, true) => Lost,
            _ => ResultUnread,
        };
        if view.panel != ResultUnread {
            view.button = button(&["下一步"])
                .or_else(|| {
                    unique(&["下一步"])
                        .and_then(|label| label.point)
                        .filter(|&p| variables_enter_active(pixels, p))
                })
                .or_else(|| {
                    let LogicalPoint([rx, ry]) = unique(&["出击记录", "出击纪录"])?.point?;
                    button(&["确认"]).filter(|p| {
                        rx < 640 && p.0[0] > 640 && ry >= 500 && p.0[1].abs_diff(ry) <= 30
                    })
                });
        }
        return;
    }
    if !matches!(page, PageId::Confirmation | PageId::NetworkDialog) {
        let run_summary = has("所需时间")
            && has("完成时间")
            && has("分数")
            && any(&["危险变数", "危险变量", "外围"]);
        let reward_summary = (has("出击记录") || has("出击纪录"))
            && has("奖励")
            && !(has("探险结果") || has("探索结果"));
        let lv80_reward_summary = !(has("探险结果") || has("探索结果"))
            && has("未知")
            && has("无法测定")
            && (has("战斗失败") || has("战斗胜利") || has("奖励"));
        let fail_tip_summary = !(has("探险结果") || has("探索结果"))
            && labels
                .iter()
                .any(|label| label.text.eq_ignore_ascii_case("TIP"))
            && (has("敌人资讯")
                || has("战斗员潜力")
                || joined.contains("干员获得更进一步的成长"));
        if run_summary || reward_summary || lv80_reward_summary || fail_tip_summary {
            view.panel = if fail_tip_summary { Tip } else { Summary };
            let primary = if fail_tip_summary {
                &["下一步"][..]
            } else {
                &["确认"][..]
            };
            let confirm = button(primary)
                .filter(|p| p.0[0] >= 1000 && p.0[1] >= 600)
                .or_else(|| {
                    unique(primary)
                        .and_then(|label| label.point)
                        .filter(|&p| variables_enter_active(pixels, p))
                });
            view.button = if reward_summary {
                unique(&["出击记录", "出击纪录"])
                    .and_then(|label| label.point)
                    .and_then(|LogicalPoint([rx, ry])| {
                        confirm.filter(|p| rx < p.0[0] && ry >= 500 && p.0[1].abs_diff(ry) <= 30)
                    })
            } else {
                confirm
            };
            return;
        }
    }
    if page == PageId::PowerNotice {
        return;
    }

    let recommended_level = |label: &Label| {
        label.point.is_some_and(|p| {
            labels.iter().any(|other| {
                matches!(other.text.as_str(), "建议" | "推荐")
                    && other
                        .point
                        .is_some_and(|op| op.0[0] < p.0[0] && op.0[1].abs_diff(p.0[1]) <= 18)
            })
        })
    };
    let levels: Vec<_> = labels
        .iter()
        .filter(|label| !recommended_level(label))
        .filter_map(|label| label.level().map(|level| (level, label)))
        .collect();
    if let Some((first, _)) = levels.first()
        && levels.iter().all(|(level, _)| level == first)
    {
        view.level = Some(*first);
    }
    if joined.contains("此前进行的出击") || joined.contains("有进行中的出击资讯") {
        view.panel = Resume;
        if (joined.contains("出击信息仍然保留") && joined.contains("是否继续"))
            || (joined.contains("有进行中的出击资讯") && joined.contains("是否要继续进行"))
        {
            view.button = button(&["继续", "继续进行", "确认"]);
        }
        return;
    }
    if (joined.contains("是否以该难度进入") || joined.contains("要以该难度进入吗"))
        && (joined.contains("出击") || has("危险变数") || has("模拟出击") || has("免费出击"))
    {
        if has("模拟出击") || has("免费出击") {
            view.panel = Simulation;
            view.button = button(&["模拟出击"]).or_else(|| button(&["免费出击"]));
        } else {
            // "出击" by itself can spend a resource. Never infer free from a missing price.
            view.panel = Payment;
        }
        return;
    }

    // The ordinary confirmation gateway retains ownership of every other dialog.
    if matches!(page, PageId::Confirmation | PageId::NetworkDialog) {
        return;
    }
    if any(&["危险变数", "危险变量"]) && has("变数列表") {
        view.panel = Variables;
        if !has("确认")
            && !has("取消")
            && !joined.contains("以太")
            && !joined.contains("埃忒耳")
        {
            view.button = button(&["进入"])
                .filter(|p| p.0[0] >= 1050 && p.0[1] >= 600)
                .or_else(|| {
                    unique(&["进入"])
                        .and_then(|label| label.point)
                        .filter(|&p| variables_enter_active(pixels, p))
                });
        }
        return;
    }
    // The December mainland menu moved 出击 under 作战指挥. The left-hand
    // item and the adjacent co-op label must be present on the same row.
    if has("作战指挥") && has("联合作战") {
        if let Some([x, y]) = unique(&["出击"])
            .and_then(|line| line.point)
            .map(|point| point.0)
            && let Some([other, oy]) = unique(&["联合作战"])
                .and_then(|line| line.point)
                .map(|point| point.0)
            && (180..600).contains(&x)
            && (690..1160).contains(&other)
            && (360..640).contains(&y)
            && y.abs_diff(oy) <= 40
        {
            view.panel = Command;
            view.button = Some(LogicalPoint::new(x, y));
        }
        return;
    }
    let home = matches!(page, PageId::Home | PageId::HomeAlternate);
    if home || (page == PageId::Unknown && has("作战指挥")) {
        if let Some([x, y]) = unique(&["作战指挥", "出击"])
            .and_then(|line| line.point)
            .map(|point| point.0)
            && let Some([mx, my]) = unique(&["模拟"])
                .and_then(|line| line.point)
                .map(|point| point.0)
            && let Some([cx, cy]) = unique(&["卡厄思"])
                .and_then(|line| line.point)
                .map(|point| point.0)
            && x > 950
            && x.abs_diff(mx) < 64
            && x.abs_diff(cx) < 64
            && (34..=90).contains(&my.saturating_sub(y))
            && (34..=90).contains(&cy.saturating_sub(my))
        {
            view.panel = Home;
            view.button = Some(LogicalPoint::new(x, y));
            return;
        }
        if home {
            return;
        }
    }
    let carousel = (has("出击") || has("卡厄思解析室") || has("次元奇异点"))
        && (has("战术优化") || has("战术最佳化"))
        && (has("出击记录") || has("出击纪录"))
        && has("进入");
    let lobby = carousel
        || (has("出击准备")
            && (any(&[
                "出击记录",
                "出击纪录",
                "甄别主战员",
                "筛选战斗员",
                "出击排名",
                "极限排名",
                "卡厄思解析室",
                "次元奇点",
                "次元奇异点",
                "战术优化",
                "战术最佳化",
            ]) || (has("出击") && !levels.is_empty())));
    let formation = (has("进入")
        || has("战斗员配置")
        || has("主战员配置")
        || joined.contains("进入10以太")
        || joined.contains("进入30以太")
        || joined.contains("进入10埃忒耳")
        || joined.contains("进入30埃忒耳"))
        && (any(&["危险变数", "危险变量", "硬核模式", "极限模式"])
            || (has("可获得战利品")
                && (has("无法获取存储数据") || has("无法获得存档资料"))))
        && (has("出击") || has("出击准备") || has("硬核") || has("极限"));
    let selection = levels.len() >= 2 && any(&["难度选择", "选择难度"]) && joined.contains("出击");
    if !lobby && !formation && !selection {
        return;
    }
    if any(&[
        "30以太",
        "以太30",
        "以太不足",
        "30埃忒耳",
        "埃忒耳30",
        "埃忒耳不足",
    ]) {
        view.panel = Payment;
        return;
    }
    if carousel && !selection {
        view.panel = Lobby;
        if !has("确认")
            && !has("取消")
            && !joined.contains("以太")
            && !joined.contains("埃忒耳")
            && let [(level, row)] = levels.as_slice()
            && let Some(LogicalPoint([x, y])) = row.point
            && (570..=710).contains(&x)
            && (295..=370).contains(&y)
        {
            if let Some(wanted) = config.difficulty.filter(|wanted| wanted != level) {
                view.level_button = carousel_arrow(pixels, wanted > *level);
            } else {
                view.button = button(&["进入"]).filter(|p| lobby_enter(pixels, *p));
            }
        }
        return;
    }

    if !formation && let Some(wanted) = config.difficulty {
        let mut rows = levels.iter().filter(|(level, _)| *level == wanted);
        view.level_button = rows
            .next()
            .filter(|_| rows.next().is_none())
            .and_then(|(_, line)| line.point);
        if levels.len() == 1 && view.level != Some(wanted) {
            view.level_button = unique(&["选择难度", "难度选择"]).and_then(|label| label.point);
        }
    }
    view.panel = if selection {
        Difficulty
    } else if formation {
        Formation
    } else {
        Lobby
    };
    view.button = match view.panel {
        Lobby => button(&["出击准备"]),
        Formation => {
            let mut merged_storage: Vec<Label>;
            let mut formation_labels = labels;
            let mut enter = button(&["进入", "进入10以太", "进入10埃忒耳"]).or_else(|| {
                unique(&["进入"])
                    .and_then(|label| label.point)
                    .filter(|&p| formation_enter_active(pixels, p))
            });
            if enter.is_none()
                && formation_enter_active(pixels, LogicalPoint::new(920, 660))
                && let Some(pill_provider) =
                    entry_ocr::for_site(Some(provider), OcrSite::SortieEnterButton)
                && let Some(pill_lines) = entry_ocr::lines(
                    pixels,
                    pill_provider,
                    OcrSite::SortieEnterButton,
                    FORMATION_ENTER_CROP,
                )
            {
                let pill_labels: Vec<Label> = pill_lines
                    .into_iter()
                    .map(|mut line| {
                        if let Some([l, t, r, b]) = line.rect {
                            let (ox, oy) = (
                                f64::from(FORMATION_ENTER_CROP.x),
                                f64::from(FORMATION_ENTER_CROP.y),
                            );
                            line.rect = Some([l + ox, t + oy, r + ox, b + oy]);
                        }
                        Label::read(line, pixels)
                    })
                    .collect();
                let pill_joined = pill_labels
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<String>();
                if [
                    "30以太",
                    "以太30",
                    "以太不足",
                    "30埃忒耳",
                    "埃忒耳30",
                    "埃忒耳不足",
                    "理性",
                    "水晶",
                    "购买",
                    "兑换",
                    "消耗",
                    "支付",
                    "补充",
                ]
                .iter()
                .any(|key| pill_joined.contains(key))
                {
                    view.panel = Payment;
                    view.button = None;
                    view.entry_cost = None;
                    return;
                }
                merged_storage = labels.to_vec();
                for label in pill_labels {
                    let duplicate = merged_storage.iter().any(|existing| {
                        existing.text == label.text
                            && match (existing.point, label.point) {
                                (Some(a), Some(b)) => {
                                    a.0[0].abs_diff(b.0[0]) <= 24 && a.0[1].abs_diff(b.0[1]) <= 24
                                }
                                (None, None) => true,
                                _ => false,
                            }
                    });
                    if !duplicate {
                        merged_storage.push(label);
                    }
                }
                formation_labels = &merged_storage;
                let find_unique = |names: &[&str]| {
                    let mut found = formation_labels
                        .iter()
                        .filter(|label| names.contains(&label.text.as_str()));
                    found.next().filter(|_| found.next().is_none())
                };
                enter = find_unique(&["进入", "进入10以太", "进入10埃忒耳"])
                    .filter(|label| label.active)
                    .and_then(|label| label.point)
                    .or_else(|| {
                        find_unique(&["进入"])
                            .and_then(|label| label.point)
                            .filter(|&p| formation_enter_active(pixels, p))
                    });
            }
            if let Some(LogicalPoint([x, y])) = enter
                && x >= 825
                && y >= 510
            {
                let has_label = |text: &str| formation_labels.iter().any(|line| line.text == text);
                let unique_label = |names: &[&str]| {
                    let mut found = formation_labels
                        .iter()
                        .filter(|label| names.contains(&label.text.as_str()));
                    found.next().filter(|_| found.next().is_none())
                };
                let named_aether = formation_labels
                    .iter()
                    .filter(|label| label.text.contains("以太") || label.text.contains("埃忒耳"))
                    .count()
                    == 1
                    && (has_label("进入10以太")
                        || has_label("进入10埃忒耳")
                        || unique_label(&["10以太", "以太10", "10埃忒耳", "埃忒耳10"])
                            .and_then(|label| label.point)
                            .is_some_and(|p| {
                                p.0[1].abs_diff(y) <= 26
                                    && (35..=320).contains(&p.0[0].saturating_sub(x))
                            }));
                let pill_numbers: Vec<_> = formation_labels
                    .iter()
                    .filter(|label| {
                        !label.text.is_empty()
                            && label.text.bytes().all(|b| b.is_ascii_digit())
                            && label.point.is_some_and(|p| {
                                p.0[1].abs_diff(y) <= 26
                                    && (150..=350).contains(&p.0[0].saturating_sub(x))
                            })
                    })
                    .collect();
                let icon_aether = pill_numbers.len() == 1
                    && pill_numbers[0].text == "10"
                    && pill_numbers[0]
                        .point
                        .is_some_and(|p| aether_canister_icon(pixels, p));
                if named_aether || icon_aether {
                    view.entry_cost = Some(ENTRY_AETHER);
                }
            }
            enter
        }
        _ => None,
    };
}
