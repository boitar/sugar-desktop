use crate::{OcrLine, OcrProvider, OcrResult, OcrSite, Pixels, Rect};
use serde_json::Value;
use sugar_assets::Entry;
use sugar_core::codex_affixes::{AffixEvidence, AffixFamily, VisibleAffix};

pub(crate) fn for_site(
    provider: Option<&dyn OcrProvider>,
    site: OcrSite,
) -> Option<&dyn OcrProvider> {
    provider.filter(|p| p.supports(site))
}

pub(crate) fn lines(
    pixels: Pixels<'_>,
    provider: &dyn OcrProvider,
    site: OcrSite,
    area: Rect,
) -> Option<Vec<OcrLine>> {
    match provider.recognize(site, pixels.crop(area)?)? {
        OcrResult::Text(lines) => Some(lines),
        OcrResult::Number(_) => None,
    }
}

pub(crate) fn line(
    pixels: Pixels<'_>,
    provider: &dyn OcrProvider,
    site: OcrSite,
    area: Rect,
) -> Option<String> {
    let lines = lines(pixels, provider, site, area)?;
    let [line] = lines.as_slice() else {
        return None;
    };
    let text = normalize(&line.text);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn normalize(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| match ch {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(ch) - 0xfee0).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

pub(crate) fn affix_tag(
    text: &str,
    labels: &Value,
    has_digit_ink: bool,
) -> Result<VisibleAffix, Option<AffixFamily>> {
    let text = match text.chars().next() {
        Some('[') => text[1..].strip_suffix(']').ok_or(None)?,
        Some('【') => text
            .strip_prefix('【')
            .and_then(|body| body.strip_suffix('】'))
            .ok_or(None)?,
        _ => text,
    };
    let split = text
        .find(|ch: char| ch.is_ascii_digit())
        .unwrap_or(text.len());
    let (raw_name, tier) = text.split_at(split);
    let simplified: String = raw_name
        .chars()
        .map(crate::item_ocr::simplified_char)
        .collect();
    let canonical_name = match simplified.as_str() {
        "菁英" => "精英",
        "疾患" => "疾病",
        "坏死" => "坏疽",
        "松懈" | "大意" => "疏忽",
        other => other,
    };
    let mut matches = AffixFamily::ALL.into_iter().filter(|family| {
        let entry = &labels[family.name()];
        let primary = entry["name"].as_str();
        primary == Some(raw_name)
            || primary == Some(simplified.as_str())
            || primary == Some(canonical_name)
            || entry["aliases"].as_array().is_some_and(|aliases| {
                aliases.iter().filter_map(Value::as_str).any(|alias| {
                    alias == raw_name
                        || alias
                            .chars()
                            .map(crate::item_ocr::simplified_char)
                            .collect::<String>()
                            == simplified
                })
            })
    });
    let family = matches
        .next()
        .filter(|_| matches.next().is_none())
        .ok_or(None)?;
    let tier = match tier.as_bytes() {
        [] if family.max_tier() == 1 && !has_digit_ink => 1,
        [digit @ b'1'..=b'4'] if has_digit_ink => digit - b'0',
        _ => return Err(Some(family)),
    };
    if tier > family.max_tier() {
        return Err(Some(family));
    }
    Ok(VisibleAffix { family, tier })
}

pub(crate) fn read_affix(
    evidence: &mut AffixEvidence,
    pixels: Pixels<'_>,
    entry: &Entry,
    provider: &dyn OcrProvider,
    area: Rect,
    has_digit_ink: bool,
) {
    let read = line(pixels, provider, OcrSite::AffixTag, area)
        .ok_or(None)
        .and_then(|text| affix_tag(&text, &entry.codex_affixes["labels"], has_digit_ink));
    match read {
        Ok(tag) => {
            if !evidence.visible.contains(&tag) {
                evidence.visible.push(tag);
            }
        }
        Err(family) => {
            evidence.unread_rows += 1;
            evidence.unread_full_rows += 1;
            evidence.unread_tiers.extend(family);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlainSeasonModifier {
    Affix(VisibleAffix),
    OtherKnown,
    Unknown,
}

fn number_before(text: &str, suffix: &str) -> Option<u32> {
    let idx = text.find(suffix)?;
    let prefix = &text[..idx];
    let digits: String = prefix
        .chars()
        .rev()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

fn number_after(text: &str, prefix: &str) -> Option<u32> {
    let idx = text.find(prefix)?;
    let rest = &text[idx + prefix.len()..];
    let digits: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

/// Classify a plain-text S6 season chaos difficulty modifier line (no orange `【...】` prefix).
pub(crate) fn classify_plain_season_modifier(raw: &str) -> PlainSeasonModifier {
    let norm: String = normalize(raw)
        .trim_start_matches(['·', '•', '・', '‧', '∙', '.', '-', '—'])
        .chars()
        .map(crate::item_ocr::simplified_char)
        .collect::<String>()
        .to_ascii_lowercase();
    if norm.is_empty() {
        return PlainSeasonModifier::Unknown;
    }
    // 1. Tyrant (暴君1..4): 在菁英區域和BOSS區域中，怪物的攻擊力和HP增加10%/20%/30%/40%
    if norm.contains("攻击力和hp增加") {
        let tier = match number_after(&norm, "攻击力和hp增加") {
            Some(10) => Some(1),
            Some(20) => Some(2),
            Some(30) => Some(3),
            Some(n) if n >= 40 => Some(4),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Tyrant,
                tier,
            })
        });
    }
    // 2. Elite (精英1..4): 新增2/4/6/8個菁英區域
    if (norm.contains("新增") || norm.contains("增加"))
        && (norm.contains("菁英区域") || norm.contains("精英区域"))
    {
        let count = number_before(&norm, "个菁英区域")
            .or_else(|| number_before(&norm, "个精英区域"))
            .or_else(|| number_after(&norm, "新增"))
            .or_else(|| number_after(&norm, "增加"));
        let tier = match count {
            Some(2) => Some(1),
            Some(4) => Some(2),
            Some(6) => Some(3),
            Some(n) if n >= 8 => Some(4),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Elite,
                tier,
            })
        });
    }
    // 3. Disease (疾病1..4): 最大HP減少20%/30%/40%/50%
    if norm.contains("最大hp减少") {
        let tier = match number_after(&norm, "最大hp减少") {
            Some(n) if n <= 20 && n > 0 => Some(1),
            Some(30) => Some(2),
            Some(40) => Some(3),
            Some(n) if n >= 50 => Some(4),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Disease,
                tier,
            })
        });
    }
    // 4. Loss (损失1..4): 在戰鬥中獲得的信用點數減少40%/50%/60%/70%
    if norm.contains("信用点") && norm.contains("减少") {
        let tier = match number_after(&norm, "减少") {
            Some(n) if n <= 40 && n > 0 => Some(1),
            Some(50) => Some(2),
            Some(60) => Some(3),
            Some(n) if n >= 70 => Some(4),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Loss,
                tier,
            })
        });
    }
    // 5. Decay (坏疽1..3): 從第2回合起，回合開始時HP減少3%/4%/5% (and higher tiers 6/7/10% clamped to 3)
    if norm.contains("回合开始时hp减少") {
        let tier = match number_after(&norm, "回合开始时hp减少") {
            Some(n) if n <= 3 && n > 0 => Some(1),
            Some(4) => Some(2),
            Some(n) if n >= 5 => Some(3),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Decay,
                tier,
            })
        });
    }
    // 6. Rage (愤怒1..2): 怪物每3回合獲得1/2/3士氣
    if norm.contains("每3回合获得") && norm.contains("士气") {
        let tier = match number_before(&norm, "士气")
            .or_else(|| number_after(&norm, "每3回合获得"))
        {
            Some(1) => Some(1),
            Some(n) if n >= 2 => Some(2),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Rage,
                tier,
            })
        });
    }
    // 7. Armor (硬化1..2): 怪物每3回合獲得1/2不屈
    if norm.contains("每3回合获得") && norm.contains("不屈") {
        let tier = match number_before(&norm, "不屈")
            .or_else(|| number_after(&norm, "每3回合获得"))
        {
            Some(1) => Some(1),
            Some(n) if n >= 2 => Some(2),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Armor,
                tier,
            })
        });
    }
    // 8. Revenge (复仇1..2): 每當怪物死亡時，其他怪物獲得士氣1/2/3
    if norm.contains("怪物死亡时") && norm.contains("获得士气") {
        let tier = match number_after(&norm, "获得士气") {
            Some(1) => Some(1),
            Some(n) if n >= 2 => Some(2),
            _ => None,
        };
        return tier.map_or(PlainSeasonModifier::Unknown, |tier| {
            PlainSeasonModifier::Affix(VisibleAffix {
                family: AffixFamily::Revenge,
                tier,
            })
        });
    }
    // 9. Careless (疏忽/鬆懈1): 每回合開始時，隨機丟棄1張
    if norm.contains("每回合开始时") && norm.contains("随机丢弃") {
        return PlainSeasonModifier::Affix(VisibleAffix {
            family: AffixFamily::Careless,
            tier: 1,
        });
    }
    // 10. Anxiety (不安1): 在安全區域無法休息 (distinct from rest-heal reduction below)
    if norm.contains("安全区域无法休息") {
        return PlainSeasonModifier::Affix(VisibleAffix {
            family: AffixFamily::Anxiety,
            tier: 1,
        });
    }
    // Other official S6 / Zero penalty lines outside the 10 configurable AffixFamily groups.
    const OTHER_KNOWN_PHRASES: &[&str] = &[
        "安全区域休息时恢复量减少",
        "怪物的hp增加",
        "装备能力值减少",
        "固定伤害",
        "治愈量减少",
        "治疗量减少",
        "无法因治愈",
        "恢复压力",
        "怪物的能力值",
        "所受伤害量增加",
        "压力增加",
        "打击次数变更",
        "栖息于此",
    ];
    if OTHER_KNOWN_PHRASES.iter().any(|phrase| norm.contains(phrase))
        || (norm.contains("阻挡") && norm.contains("伤害"))
        || (norm.contains("攻击卡牌") && norm.contains("回合结束"))
    {
        return PlainSeasonModifier::OtherKnown;
    }
    PlainSeasonModifier::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn affix_whitelist_checks_all_families_with_pixel_and_tier_evidence() {
        let names = [
            "暴君", "精英", "疾病", "损失", "坏疽", "愤怒", "硬化", "复仇", "疏忽", "不安",
        ];
        let labels: Value = AffixFamily::ALL
            .into_iter()
            .zip(names)
            .map(|(family, name)| (family.name().to_owned(), json!({"name": name})))
            .collect::<serde_json::Map<_, _>>()
            .into();
        for (family, name) in AffixFamily::ALL.into_iter().zip(names) {
            let digit = family.max_tier();
            assert_eq!(
                affix_tag(&format!("【{name}{digit}】"), &labels, true),
                Ok(VisibleAffix {
                    family,
                    tier: digit
                })
            );
            assert_eq!(
                affix_tag(&format!("{name}{}", digit + 1), &labels, true),
                Err(Some(family))
            );
            assert_eq!(
                affix_tag(&format!("{name}1"), &labels, false),
                Err(Some(family))
            );
            if digit == 1 {
                assert_eq!(
                    affix_tag(name, &labels, false),
                    Ok(VisibleAffix { family, tier: 1 })
                );
                assert_eq!(affix_tag(name, &labels, true), Err(Some(family)));
            } else {
                assert_eq!(affix_tag(name, &labels, false), Err(Some(family)));
            }
        }
        assert_eq!(
            affix_tag("【鬆懈1】", &labels, true),
            Ok(VisibleAffix {
                family: AffixFamily::Careless,
                tier: 1
            })
        );
        assert_eq!(
            affix_tag("【菁英4】", &labels, true),
            Ok(VisibleAffix {
                family: AffixFamily::Elite,
                tier: 4
            })
        );
        assert_eq!(
            affix_tag("【疾患2】", &labels, true),
            Ok(VisibleAffix {
                family: AffixFamily::Disease,
                tier: 2
            })
        );
        assert_eq!(
            affix_tag("【損失3】", &labels, true),
            Ok(VisibleAffix {
                family: AffixFamily::Loss,
                tier: 3
            })
        );
        assert_eq!(normalize(" ［ 疾 病 ２ ］ "), "[疾病2]");
        for text in [
            "",
            "HARDEN2",
            "[硬化2",
            "硬化2]",
            "硬",
            "疾病1级",
            "包含硬化2",
            "受损失2",
            "無法獲取存儲數據",
        ] {
            assert!(affix_tag(text, &labels, true).is_err(), "{text}");
        }
    }

    #[test]
    fn s6_plain_season_modifiers_map_all_ten_families_and_other_known_penalties() {
        let expected = [
            (
                "· 在菁英區域和BOSS區域中，怪物的攻擊力和HP增加40%",
                AffixFamily::Tyrant,
                4,
            ),
            ("· 新增6個菁英區域", AffixFamily::Elite, 3),
            ("· 最大HP減少30%", AffixFamily::Disease, 2),
            ("· 在戰鬥中獲得的信用點數減少70%", AffixFamily::Loss, 4),
            ("· 從第2回合起，回合開始時HP減少3%", AffixFamily::Decay, 1),
            ("· 從第2回合起，回合開始時HP減少10%", AffixFamily::Decay, 3),
            ("· 怪物每3回合獲得2士氣", AffixFamily::Rage, 2),
            ("· 怪物每3回合獲得1不屈", AffixFamily::Armor, 1),
            ("· 每當怪物死亡時，其他怪物獲得士氣2", AffixFamily::Revenge, 2),
            ("· 每回合開始時，隨機丟棄1張", AffixFamily::Careless, 1),
            ("· 在安全區域無法休息", AffixFamily::Anxiety, 1),
        ];
        for (text, family, tier) in expected {
            assert_eq!(
                classify_plain_season_modifier(text),
                PlainSeasonModifier::Affix(VisibleAffix { family, tier }),
                "{text}"
            );
        }
        for other in [
            "· 在安全區域休息時恢復量減少40%",
            "· 菁英、BOSS怪物的HP增加30%",
            "· 裝備能力值減少50%",
            "· 卡牌治癒量減少20%",
            "· 無法因治癒而恢復壓力",
            "· 阻擋1次使菁英、BOSS怪物的HP降至低於30%的傷害",
            "· 友軍所受傷害量增加30%",
        ] {
            assert_eq!(
                classify_plain_season_modifier(other),
                PlainSeasonModifier::OtherKnown,
                "{other}"
            );
        }
        assert_eq!(
            classify_plain_season_modifier("???乱码???"),
            PlainSeasonModifier::Unknown
        );
    }
}
