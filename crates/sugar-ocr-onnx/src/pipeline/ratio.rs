//! Bounded counters only. Prices, free-form text and overflowing PT values have other semantics.

use super::{TextBox, ascii_digits, crop_image};
use crate::OcrUnavailable;
use image::RgbImage;
use sugar_vision::{Crop, OcrLine};

pub(crate) const COUNT_DIGITS: usize = 2;

fn parts(left: &str, right: &str, digits: usize) -> Option<(u32, u32)> {
    if left.len() > digits
        || right.len() > digits
        || right.starts_with('0')
        || !ascii_digits(left)
        || !ascii_digits(right)
    {
        return None;
    }
    let (value, total) = (left.parse().ok()?, right.parse().ok()?);
    (value <= total).then_some((value, total))
}

pub(crate) fn parse(text: &str, digits: usize) -> Option<(u32, u32)> {
    let (left, right) = text.split_once('/')?;
    parts(left.trim(), right.trim(), digits)
}

pub(crate) fn count(lines: &[OcrLine]) -> Option<u32> {
    if let [line] = lines {
        return parse(&line.text, COUNT_DIGITS).map(|pair| pair.0);
    }
    // Up to three boxes: "2", "/", "6". The detector expands overlapping
    // boxes, so compare their vertical spans and horizontal centres.
    if !(2..=3).contains(&lines.len()) {
        return None;
    }
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i != 0 {
            let [l, t, r, b] = lines[i - 1].rect?;
            let [x, y, u, v] = line.rect?;
            let overlap = b.min(v) - t.max(y);
            if x + u <= l + r || overlap <= 0. || 2. * overlap < (b - t).max(v - y) {
                return None;
            }
            text.push(' ');
        }
        text.push_str(&line.text);
    }
    parse(&text, COUNT_DIGITS).map(|pair| pair.0)
}

/// Read the two numbers once, only when the first pass saw a digit run instead
/// of a ratio. A visible slash can be omitted or misread as one extra digit.
pub(crate) fn retry(
    raw: &str,
    crop: Crop<'_>,
    digits: usize,
    mut read: impl FnMut(&RgbImage, TextBox) -> Result<Option<String>, OcrUnavailable>,
) -> Result<Option<(u32, u32)>, OcrUnavailable> {
    let raw = raw.trim();
    if !(2..=digits * 2 + 1).contains(&raw.len()) || !ascii_digits(raw) {
        return Ok(None);
    }
    let image = crop_image(crop);
    let Some([left, right]) = split(&image) else {
        return Ok(None);
    };
    let Some(a) = read(&image, left)? else {
        return Ok(None);
    };
    let Some(b) = read(&image, right)? else {
        return Ok(None);
    };
    let (a, b) = (a.trim(), b.trim());
    let n = a.len() + b.len();
    if !(n..=n + 1).contains(&raw.len()) || !raw.starts_with(a) || !raw.ends_with(b) {
        return Ok(None);
    }
    Ok(parts(a, b, digits))
}

/// Look for one isolated '/' in the native 720p crop, not in the stretched
/// detector input. Disabled counters use grey ink. Never split at the midpoint.
fn split(image: &RgbImage) -> Option<[TextBox; 2]> {
    let (w, h) = image.dimensions();
    let threshold = if image.pixels().any(|p| p.0.iter().all(|&c| c >= 200)) {
        200
    } else {
        135
    };
    let ink = |x, y| image.get_pixel(x, y).0.iter().all(|&c| c >= threshold);
    let column = |x| (0..h).any(|y| ink(x, y));
    let mut found = None;
    let mut start = 0;
    for end in 0..=w {
        if end != w && column(end) {
            continue;
        }
        if (4..=8).contains(&(end - start))
            && let Some((top, bottom)) = slash(start, end, h, ink)
        {
            if found.is_some() || !(0..start).any(column) || !(end..w).any(column) {
                return None;
            }
            let top = top.saturating_sub(3);
            let bottom = (bottom + 3).min(h);
            found = Some([
                TextBox {
                    left: 0,
                    top,
                    right: start,
                    bottom,
                },
                TextBox {
                    left: end,
                    top,
                    right: w,
                    bottom,
                },
            ]);
        }
        start = end + 1;
    }
    found
}

fn slash(left: u32, right: u32, h: u32, ink: impl Fn(u32, u32) -> bool) -> Option<(u32, u32)> {
    let row = |y| (left..right).any(|x| ink(x, y));
    let top = (0..h).find(|&y| row(y))?;
    let bottom = (0..h).rfind(|&y| row(y))? + 1;
    if !(13..=22).contains(&(bottom - top)) || top == 0 || bottom == h {
        return None;
    }
    // The stroke runs continuously from top right to bottom left.
    let mut previous = right - 1;
    for y in top..bottom {
        let a = (left..right).find(|&x| ink(x, y))?;
        let b = (left..right).rfind(|&x| ink(x, y))?;
        if b - a > 2 || b > previous || previous - b > 1 {
            return None;
        }
        previous = b;
    }
    (previous <= left + 1).then_some((top, bottom))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalOcr, ModelConfig, ModelHashes};
    use sugar_vision::{OcrResult, OcrSite, Rect, RgbaFrame, Rotation};

    const REGION: Rect = Rect {
        x: 408,
        y: 579,
        w: 44,
        h: 32,
    };

    fn ratio_frame(slashes: &[i32], mirror: bool, ink: u8) -> RgbaFrame {
        let mut rgba = vec![0; sugar_vision::FRAME_BYTES];
        for y in 0..16 {
            let mut mark = |x| {
                let x = if mirror { REGION.w - 1 - x } else { x };
                let i = ((REGION.y + 7 + y) * 1280 + REGION.x + x) as usize * 4;
                rgba[i..i + 3].fill(ink);
            };
            for x in (3..10).chain(34..41) {
                mark(x);
            }
            for x in slashes {
                let col = x + 3 - y / 4;
                mark(col);
                mark(col + 1);
            }
        }
        RgbaFrame::new(rgba).unwrap()
    }

    #[test]
    fn missing_slash_requires_one_real_separator_and_agreeing_digits() {
        for ink in [148, 255] {
            let frame = ratio_frame(&[14], false, ink);
            let crop = frame.view(Rotation::Normal, None).crop(REGION).unwrap();
            for (raw, a, b, expected) in [
                ("16", "1", "6", Some((1, 6))),
                ("176", "1", "6", Some((1, 6))),
                ("06", "0", "6", Some((0, 6))),
                ("16", "0", "6", None),
                ("16", "1", "5", None),
                ("76", "7", "6", None),
                ("10", "1", "0", None),
                ("16", "", "6", None),
            ] {
                let mut seen = Vec::new();
                let result = retry(raw, crop, COUNT_DIGITS, |_, region| {
                    seen.push((region.left, region.right));
                    Ok(Some(if region.left == 0 { a } else { b }.into()))
                })
                .unwrap();
                assert_eq!(result, expected, "{raw}");
                assert_eq!(seen, [(0, 14), (19, 44)]);
            }
            for invalid in ["", "1", "1/", "/6", "8/6", "1/0", "16pt", "1 6", "1.6"] {
                assert_eq!(
                    retry(invalid, crop, COUNT_DIGITS, |_, _| panic!(
                        "unexpected retry"
                    ))
                    .unwrap(),
                    None
                );
            }
            assert_eq!(
                retry("16", crop, COUNT_DIGITS, |_, _| Ok(None)).unwrap(),
                None
            );
        }
    }

    #[test]
    fn blank_mirrored_double_and_dark_slashes_do_not_trigger_retry() {
        for frame in [
            ratio_frame(&[], false, 255),
            ratio_frame(&[14], true, 255),
            ratio_frame(&[14, 24], false, 255),
            ratio_frame(&[14], false, 72),
        ] {
            let crop = frame.view(Rotation::Normal, None).crop(REGION).unwrap();
            assert_eq!(
                retry("16", crop, COUNT_DIGITS, |_, _| panic!("unexpected retry")).unwrap(),
                None
            );
        }
    }

    /// One tab-separated row per private frame: path, x, y, w, h, truth, optional
    /// injected first pass. Only the primary recognition can be injected.
    #[test]
    #[ignore = "requires SUGAR_TEST_OCR_MODELS, SUGAR_TEST_RATIO_HASHES and SUGAR_TEST_RATIO_ROWS"]
    fn offline_labeled_ratios() {
        let hashes = std::env::var("SUGAR_TEST_RATIO_HASHES").unwrap();
        let mut values = hashes.split_whitespace().map(|s| {
            assert_eq!(s.len(), 64);
            std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        });
        let hashes = ModelHashes {
            detector: values.next().unwrap(),
            recognizer: values.next().unwrap(),
            dictionary: values.next().unwrap(),
            runtime: values.next().unwrap(),
        };
        let mut cfg =
            ModelConfig::from_directory(std::env::var("SUGAR_TEST_OCR_MODELS").unwrap(), hashes);
        if std::env::var("SUGAR_AUDIT_DIRECTML").as_deref() == Ok("1") {
            cfg = cfg.prefer_directml();
        }
        let provider = LocalOcr::load(&cfg);
        eprintln!("backend: {:?}", provider.backend_name());
        let rows = std::env::var("SUGAR_TEST_RATIO_ROWS").unwrap();
        assert!(!rows.trim().is_empty());
        for row in rows.lines() {
            let mut cells = row.split('\t');
            let img = image::open(cells.next().unwrap()).unwrap().into_rgba8();
            let (w, h) = img.dimensions();
            let frame = RgbaFrame::from_capture(img.into_raw(), w, h).unwrap();
            let [x, y, w, h] =
                std::array::from_fn(|_| cells.next().unwrap().parse::<i32>().unwrap());
            let crop = frame
                .view(Rotation::Normal, None)
                .crop(Rect { x, y, w, h })
                .unwrap();
            let truth = cells.next().unwrap();
            let injection = cells.next();
            if injection == Some("read") {
                let value = provider.infer(OcrSite::MemoryRefreshCount, crop).unwrap();
                eprintln!("memory {truth}: {value:?}");
                assert_eq!(
                    value,
                    Some(OcrResult::Number(parse(truth, COUNT_DIGITS).unwrap().0))
                );
                continue;
            }
            let digits = if injection.is_some() { COUNT_DIGITS } else { 4 };
            let expected = parse(truth, digits).unwrap();
            if injection.is_some() {
                assert_eq!(
                    provider.infer(OcrSite::MemoryRefreshCount, crop).unwrap(),
                    Some(OcrResult::Number(expected.0))
                );
            }
            let mut pipeline = provider.backend.as_ref().unwrap().borrow_mut();
            let raw = match injection {
                Some(text) => text.to_owned(),
                None => {
                    let image = crop_image(crop);
                    pipeline
                        .read_line(&image, TextBox::full(&image))
                        .unwrap()
                        .unwrap()
                }
            };
            let result = retry(&raw, crop, digits, |image, region| {
                pipeline.read_line(image, region)
            })
            .unwrap();
            eprintln!(
                "{truth}, first pass {raw}, injected={}, split {result:?}",
                injection.is_some()
            );
            assert_eq!(result, Some(expected));
        }
    }
}
