use super::{Pixels, rgb};
use crate::{OcrProvider, OcrResult, OcrSite, Rect};
use sugar_core::combat::TeamVitals;

pub(super) fn vitals(pixels: Pixels<'_>) -> TeamVitals {
    // Confirm both ends of the team stripe. Enemy bars, solid loading
    // overlays and portrait stress stripes do not share these boundaries.
    let luma = |x, y| rgb(pixels, x, y).into_iter().sum::<i32>();
    let edge = [26, 28, 30].into_iter().any(|y| {
        luma(30, y) >= luma(30, 35) + 50
            && luma(502, y) >= luma(502, 35) + 35
            && luma(505, y) >= luma(521, y) + 35
    });
    let mut result = TeamVitals::default();
    // The shield rim is a second independent anchor: the animation can
    // brighten the scene immediately under the left end of the bar.
    if !edge && !shield_badge(pixels) {
        return result;
    }
    let filled = |x| {
        [24, 27, 31].into_iter().any(|y| {
            let [r, g, b] = rgb(pixels, x, y);
            (g >= 141 && g > r + 45 && g > b + 28)
                || ((100..=154).contains(&b)
                    && (70..=189).contains(&g)
                    && (212..=254).contains(&(r * 3 / 5 + g)))
        })
    };
    // Include shaded HP before the impact. Bright digits and distant
    // effects cannot extend the stripe without supporting neighbours.
    if filled(34)
        && let Some(last) = (35..=509).rev().find(|&x| filled(x) && filled(x - 2))
    {
        result.hp_percent = Some(((last - 29) * 100 / 480) as u8);
    }
    result.status_icons = status_row(pixels);
    result
}

fn status_row(pixels: Pixels<'_>) -> Option<u8> {
    let ink = |x, y| {
        let [r, g, b] = rgb(pixels, x, y);
        r >= 151 && g >= 151 && b >= 139
    };
    // Icon and stack number belong to one small cluster. A dot or a single
    // text row in the scenery does not have tall ink like a status badge.
    let column = |x| (82..=103).filter(|&y| ink(x, y)).take(2).count() >= 2;
    let mut first = None;
    let mut last = 13;
    let mut previous = None;
    let mut count = 0;
    for x in 16..=385 {
        if x < 379 && column(x) {
            first.get_or_insert(x);
            last = x;
        } else if x - last >= 6
            && let Some(left) = first.take()
        {
            let width = last - left + 1;
            let tall = [83, 85, 99, 102]
                .into_iter()
                .filter(|&y| (left..=last).filter(|&x| ink(x, y)).take(2).count() == 2)
                .count();
            if !(9..=31).contains(&width) || tall < 2 {
                continue;
            }
            if previous.map_or(left > 45, |x: i32| !(22..=46).contains(&(left - x))) {
                break;
            }
            previous = Some(left);
            count += 1;
            if count == 10 {
                break;
            }
        }
    }
    (count > 0).then_some(count)
}

pub(crate) fn annotate_numbers(pixels: Pixels<'_>, team: &mut TeamVitals, ocr: &dyn OcrProvider) {
    let Some(fill) = team.hp_percent else {
        return;
    };
    // Tiny recognition is more accurate at this width. The wider retry
    // covers long captions that run close to the sides of the main crop.
    for area in [
        Rect {
            x: 175,
            y: 16,
            w: 180,
            h: 23,
        },
        Rect {
            x: 161,
            y: 17,
            w: 220,
            h: 22,
        },
    ] {
        if let Some((hp, max)) = read_line(pixels, ocr, area).and_then(|text| parse_hp(&text)) {
            let percent = (u64::from(hp) * 100 / u64::from(max)) as u8;
            if fill.abs_diff(percent) <= 6 {
                team.hp = Some(hp);
                team.max_hp = Some(max);
                team.hp_percent = Some(percent);
                break;
            }
        }
    }
    // The standalone cyan shield medallion is to the right of the team bar,
    // beyond the health caption. Require both its crest and the cyan connector.
    if shield_badge(pixels) {
        for area in [
            Rect {
                x: 555,
                y: 19,
                w: 60,
                h: 22,
            },
            Rect {
                x: 554,
                y: 18,
                w: 90,
                h: 22,
            },
        ] {
            if let Some(shield) =
                read_line(pixels, ocr, area).and_then(|text| positive_number(&text))
            {
                team.shield = Some(shield);
                break;
            }
        }
    }
}

fn shield_badge(pixels: Pixels<'_>) -> bool {
    let cyan = |x, y| {
        let [r, g, b] = rgb(pixels, x, y);
        b >= 194 && g >= 143 && b >= r + 56
    };
    let patch = |x, y| {
        (y - 2..=y + 2)
            .flat_map(|py| (x - 2..=x + 2).map(move |px| (px, py)))
            .filter(|&(x, y)| cyan(x, y))
            .take(4)
            .count()
            >= 4
    };
    [(519, 28), (529, 23), (547, 24), (537, 34), (537, 45)]
        .into_iter()
        .all(|(x, y)| patch(x, y))
}

fn read_line(pixels: Pixels<'_>, ocr: &dyn OcrProvider, area: Rect) -> Option<String> {
    let OcrResult::Text(lines) = ocr.recognize(OcrSite::ItemTitle, pixels.crop(area)?)? else {
        return None;
    };
    let [line] = <[_; 1]>::try_from(lines).ok()?;
    Some(line.text)
}

fn positive_number(text: &str) -> Option<u32> {
    let text = text.trim();
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>().ok().filter(|&value| value > 0)
}

fn parse_hp(text: &str) -> Option<(u32, u32)> {
    let normalized: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (u32::from(c) - u32::from('０')) as u8),
            '／' => '/',
            _ => c,
        })
        .collect();
    let (hp, max) = normalized.split_once('/')?;
    if !hp.bytes().all(|b| b.is_ascii_digit()) || !max.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hp, max) = (hp.parse().ok()?, max.parse().ok()?);
    (max > 0 && hp <= max).then_some((hp, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hp_uses_both_printed_values_and_rejects_extra_text() {
        assert_eq!(parse_hp("２３２４ ／ 2641"), Some((2324, 2641)));
        assert_eq!(parse_hp("3504/3504"), Some((3504, 3504)));
        for value in ["35043504", "25/100+30", "1/2000/55", "50/0", "237/120"] {
            assert_eq!(parse_hp(value), None, "{value}");
        }
    }
}
