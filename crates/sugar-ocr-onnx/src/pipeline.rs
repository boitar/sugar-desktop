pub(crate) mod ratio;
mod resample;

use image::RgbImage;
use resample::Filter;
use sugar_vision::{Crop, OcrLine, OcrResult, OcrSite};

pub(crate) const MIN_CONFIDENCE: f32 = 0.85;
const DB_PIXEL_THRESHOLD: f32 = 0.3;
const DB_BOX_THRESHOLD: f32 = 0.6;
const DB_UNCLIP: f64 = 1.5;
const MAX_DETECTOR_SIDE: u32 = 960;
const MAX_LINE_SIDE: u32 = 2048;
const MAX_BOXES: usize = 64;

fn crop_image(crop: Crop<'_>) -> RgbImage {
    RgbImage::from_fn(crop.width() as u32, crop.height() as u32, |x, y| {
        image::Rgb(crop.rgb(x as i32, y as i32))
    })
}

pub(crate) fn site_image(site: OcrSite, crop: Crop<'_>) -> RgbImage {
    let mut image = crop_image(crop);
    if matches!(site, OcrSite::GearMarkEffect | OcrSite::GearMarkEffectRaw) {
        // The rune is beside the first line. Wrapped letters can start underneath it.
        for x in 0..22.min(image.width()) {
            let background = *image.get_pixel(x, 0);
            for y in 0..25.min(image.height()) {
                image.put_pixel(x, y, background);
            }
        }
    }
    if site == OcrSite::Difficulty {
        for image::Rgb(rgb) in image.pixels_mut() {
            let low = rgb.iter().copied().min().unwrap_or(0);
            let high = rgb.iter().copied().max().unwrap_or(0);
            *rgb = [if low < 173 && high - low > 24 { 0 } else { 255 }; 3];
        }
    }
    if site == OcrSite::SortieEnterButton {
        // High-difficulty magenta/violet sortie Formation pills can drop PP-OCRv5
        // text detection on the white "進入" label. Only rewrite crops that
        // genuinely contain a lit violet/magenta button surface.
        let mut pill = 0usize;
        let total = (image.width() * image.height()) as usize;
        for &image::Rgb([r, g, b]) in image.pixels() {
            if b >= 70 && b >= g.saturating_add(14) && r >= g.saturating_add(4) {
                pill += 1;
            }
        }
        if total > 0 && pill * 4 >= total {
            for image::Rgb(rgb) in image.pixels_mut() {
                let [r, g, b] = *rgb;
                let ink = r.min(g).min(b) >= 165;
                *rgb = if ink { [248, 248, 248] } else { [20, 20, 28] };
            }
        }
    }
    if site == OcrSite::MemoryTitle {
        // Rare (blue) and Mythic (purple) memory titles carry a bright neon glow halo
        // that drops PP-OCR confidence below MIN_CONFIDENCE. Only rewrite crops that
        // genuinely contain colored glow strokes so white/neutral/orange crops stay intact.
        let mut blue_core = 0usize;
        let mut purple_core = 0usize;
        for &image::Rgb([r, g, b]) in image.pixels() {
            if g >= 175 && b >= 225 && b.saturating_sub(r) >= 55 {
                blue_core += 1;
            } else if r >= 195 && b >= 215 && r.saturating_sub(g) >= 35 {
                purple_core += 1;
            }
        }
        if blue_core >= 60 {
            for image::Rgb(rgb) in image.pixels_mut() {
                let [r, g, b] = *rgb;
                let ink = g >= 165 && b >= 215 && b.saturating_sub(r) >= 45;
                *rgb = if ink { [248, 248, 248] } else { [18, 18, 24] };
            }
        } else if purple_core >= 60 {
            for image::Rgb(rgb) in image.pixels_mut() {
                let [r, g, b] = *rgb;
                let ink = r >= 185 && b >= 205 && r.saturating_sub(g) >= 30;
                *rgb = if ink { [248, 248, 248] } else { [18, 18, 24] };
            }
        }
    }
    let (width, height) = match site {
        OcrSite::MaskEngravingReceipt | OcrSite::GearMarkEffectRaw => return image,
        OcrSite::CrystalDialog | OcrSite::CodexConfirmation if image.width() >= 400 => {
            return image;
        }
        OcrSite::MemoryRefreshCount | OcrSite::ShopCredits => (280, 160),
        _ => (image.width() * 2, image.height() * 2),
    };
    resample::rgb(
        &image,
        TextBox::full(&image),
        width,
        height,
        Filter::CatmullRom,
    )
}

pub(crate) struct ImageTensor {
    pub shape: [usize; 4],
    pub data: Vec<f32>,
}

impl ImageTensor {
    fn empty(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self {
            shape: [1, 3, height, width],
            data: vec![0.0; width * height * 3],
        }
    }

    fn fill(&mut self, image: &RgbImage, mean: [f32; 3], std: [f32; 3]) {
        let [_, _, height, width] = self.shape;
        let area = width * height;
        // Write one contiguous BGR plane at a time. Padded columns stay zero.
        for (channel, plane) in self.data.chunks_exact_mut(area).enumerate() {
            for (dst, src) in plane.chunks_exact_mut(width).zip(image.rows()) {
                for (value, pixel) in dst.iter_mut().zip(src) {
                    *value =
                        (f32::from(pixel.0[2 - channel]) / 255.0 - mean[channel]) / std[channel];
                }
            }
        }
    }
}

pub(crate) fn detector_tensor(
    image: &RgbImage,
    fixed_width: Option<u32>,
    fixed_height: Option<u32>,
) -> ImageTensor {
    let scale =
        (f64::from(MAX_DETECTOR_SIDE) / f64::from(image.width().max(image.height()))).min(1.0);
    let aligned = |n| ((f64::from(n) * scale / 32.0).round() as u32).max(1) * 32;
    let width = fixed_width.unwrap_or_else(|| aligned(image.width()));
    let height = fixed_height.unwrap_or_else(|| aligned(image.height()));
    let fitted = resample::rgb(image, TextBox::full(image), width, height, Filter::Triangle);
    let mut tensor = ImageTensor::empty(width, height);
    // Paddle's detector receives OpenCV channel order.
    tensor.fill(&fitted, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
    tensor
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextBox {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl TextBox {
    pub(super) fn full(image: &RgbImage) -> Self {
        Self {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        }
    }

    const fn width(self) -> u32 {
        self.right - self.left
    }
    const fn height(self) -> u32 {
        self.bottom - self.top
    }

    pub fn crop_local(self, detector: &RgbImage, crop: Crop<'_>) -> [f64; 4] {
        let scale_x = f64::from(crop.width()) / f64::from(detector.width());
        let scale_y = f64::from(crop.height()) / f64::from(detector.height());
        [
            f64::from(self.left) * scale_x,
            f64::from(self.top) * scale_y,
            (f64::from(self.right) * scale_x).min(f64::from(crop.width())),
            (f64::from(self.bottom) * scale_y).min(f64::from(crop.height())),
        ]
    }
}

pub(crate) fn recognizer_tensor(
    image: &RgbImage,
    region: TextBox,
    fixed_width: Option<u32>,
    height: u32,
) -> ImageTensor {
    let required_width = (u64::from(height) * u64::from(region.width()))
        .div_ceil(u64::from(region.height()))
        .clamp(1, u64::from(MAX_LINE_SIDE)) as u32;
    let width = fixed_width.unwrap_or_else(|| required_width.max(320));
    let line = resample::rgb(
        image,
        region,
        required_width.min(width),
        height,
        Filter::Triangle,
    );
    let mut tensor = ImageTensor::empty(width, height);
    tensor.fill(&line, [0.5; 3], [0.5; 3]);
    tensor
}

/// PP-OCR DB heatmap decoding for the game's horizontal text. Connected islands
/// are scored before expansion and mapped back to the detector source image.
pub(crate) fn detector_boxes(
    shape: &[i64],
    data: &[f32],
    source_size: (u32, u32),
) -> Option<Vec<TextBox>> {
    let (height, width) = match *shape {
        [1, 1, height, width] | [1, height, width] => {
            (usize::try_from(height).ok()?, usize::try_from(width).ok()?)
        }
        _ => return None,
    };
    if width == 0
        || height == 0
        || width > 2048
        || height > 2048
        || width.checked_mul(height)? != data.len()
        // Vectorized Sigmoid can overshoot a probability endpoint by one rounding unit.
        || data.iter().any(|p| !(-f32::EPSILON..=1.0 + f32::EPSILON).contains(p))
    {
        return None;
    }
    let (source_width, source_height) = source_size;
    let mut visited = vec![false; data.len()];
    let mut regions = Vec::new();
    let mut component = Vec::new();
    for (start, &probability) in data.iter().enumerate() {
        if visited[start] || probability <= DB_PIXEL_THRESHOLD {
            continue;
        }
        visited[start] = true;
        component.clear();
        component.push(start);
        let (mut left, mut top) = (width, height);
        let (mut right, mut bottom) = (0, 0);
        let mut inspected = 0;
        let mut confidence = 0.0_f64;
        while let Some(&offset) = component.get(inspected) {
            inspected += 1;
            confidence += f64::from(data[offset].clamp(0.0, 1.0));
            let (x, y) = (offset % width, offset / width);
            left = left.min(x);
            right = right.max(x + 1);
            top = top.min(y);
            bottom = bottom.max(y + 1);
            for yy in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let index = yy * width + xx;
                    if !visited[index] && data[index] > DB_PIXEL_THRESHOLD {
                        visited[index] = true;
                        component.push(index);
                    }
                }
            }
        }
        let confidence = confidence / inspected as f64;
        let (w, h) = ((right - left) as f64, (bottom - top) as f64);
        if w.min(h) < 3.0 || confidence < f64::from(DB_BOX_THRESHOLD) {
            continue;
        }
        let padding = DB_UNCLIP * w * h / (2.0 * (w + h));
        let sx = f64::from(source_width) / width as f64;
        let sy = f64::from(source_height) / height as f64;
        let region = TextBox {
            left: ((left as f64 - padding) * sx).floor().max(0.0) as u32,
            top: ((top as f64 - padding) * sy).floor().max(0.0) as u32,
            right: (((right as f64 + padding) * sx).ceil() as u32).min(source_width),
            bottom: (((bottom as f64 + padding) * sy).ceil() as u32).min(source_height),
        };
        if region.width() >= 3 && region.height() >= 3 {
            regions.push((confidence, region));
        }
    }
    regions.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let mut boxes: Vec<_> = regions
        .into_iter()
        .take(MAX_BOXES)
        .map(|(_, region)| region)
        .collect();
    boxes.sort_unstable_by_key(|region| (region.top, region.left));
    let mut beginning = 0;
    while beginning < boxes.len() {
        let top = boxes[beginning].top;
        let end = boxes[beginning..].partition_point(|region| region.top - top < 10) + beginning;
        boxes[beginning..end].sort_unstable_by_key(|region| region.left);
        beginning = end;
    }
    Some(boxes)
}

// For nonnegative probabilities, unsigned IEEE-754 bits have the same order.
// A single reduction checks the range and finds the maximum. Keep the first tie.
// Other inputs (including -0.0 and raw logits) need the full finite check.
fn peak(row: &[f32]) -> Option<(usize, f32, bool)> {
    let bits = row.iter().map(|x| x.to_bits()).max()?;
    if bits <= 1.0_f32.to_bits() {
        let score = f32::from_bits(bits);
        return Some((row.iter().position(|&x| x == score)?, score, true));
    }
    let mut best = (0, f32::NEG_INFINITY, true);
    for (index, &score) in row.iter().enumerate() {
        if !score.is_finite() {
            return None;
        }
        if score > best.1 {
            (best.0, best.1) = (index, score);
        }
        best.2 &= (0.0..=1.0).contains(&score);
    }
    Some(best)
}

/// Greedy CTC decoding. Blank breaks a repeated run; consecutive duplicates do
/// not contribute a second character or a second confidence observation.
pub(crate) fn decode_ctc(shape: &[i64], data: &[f32], symbols: &[String]) -> Option<(String, f32)> {
    let [1, steps, classes] = *shape else {
        return None;
    };
    let (steps, classes) = (usize::try_from(steps).ok()?, usize::try_from(classes).ok()?);
    if classes < 2
        || steps == 0
        || classes != symbols.len()
        || steps.checked_mul(classes)? != data.len()
    {
        return None;
    }
    let mut text = String::new();
    let mut previous = 0;
    let mut used = 0;
    let mut total = 0.0;
    for row in data.chunks_exact(classes) {
        let (index, score, in_range) = peak(row)?;
        if index != 0 && index != previous {
            let probability = if in_range && (row.iter().sum::<f32>() - 1.0).abs() < 0.005 {
                score
            } else {
                1.0 / row.iter().map(|&v| (v - score).exp()).sum::<f32>()
            };
            used += 1;
            total += probability;
            text.push_str(&symbols[index]);
        }
        previous = index;
    }
    (used != 0).then(|| (text, total / used as f32))
}

pub(crate) fn site_result(site: OcrSite, lines: Vec<OcrLine>) -> Option<OcrResult> {
    match site {
        OcrSite::MemoryRefreshCount => ratio::count(&lines).map(OcrResult::Number),
        OcrSite::ShopCredits => {
            let text: String = lines.iter().map(|line| line.text.trim()).collect();
            Some(OcrResult::Number(credits(&text)?))
        }
        _ => Some(OcrResult::Text(lines)),
    }
}

fn ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn credits(text: &str) -> Option<u32> {
    if ascii_digits(text) {
        return text.parse().ok();
    }
    let mut groups = text.split(',');
    let first = groups.next()?;
    if !ascii_digits(first) || first.len() > 3 {
        return None;
    }
    groups.try_fold(first.parse::<u32>().ok()?, |value, group| {
        if group.len() != 3 || !ascii_digits(group) {
            return None;
        }
        value.checked_mul(1000)?.checked_add(group.parse().ok()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sugar_vision::{Rect, RgbaFrame, Rotation};

    #[test]
    fn receipt_keeps_original_scale_and_gear_rune_erase_preserves_the_wrapped_line() {
        let mut bytes = vec![0; sugar_vision::FRAME_BYTES];
        for y in 5..50 {
            let i = (y * 1280 + 7) * 4;
            bytes[i..i + 3].fill(255);
        }
        let frame = RgbaFrame::new(bytes).unwrap();
        let crop = frame
            .view(Rotation::Normal, None)
            .crop(Rect {
                x: 0,
                y: 0,
                w: 90,
                h: 55,
            })
            .unwrap();
        let receipt = site_image(OcrSite::MaskEngravingReceipt, crop);
        assert_eq!(receipt.dimensions(), (90, 55));
        let mark = site_image(OcrSite::GearMarkEffect, crop);
        assert_eq!(mark.get_pixel(14, 16).0, [0; 3]);
        assert!(mark.get_pixel(14, 70).0[0] >= 200);
    }

    #[test]
    fn sortie_enter_button_binarizes_lit_magenta_pills_and_leaves_gray_buttons_alone() {
        let rect = Rect {
            x: 845,
            y: 620,
            w: 120,
            h: 60,
        };
        // Lit magenta pill with bright white glyph pixels.
        let mut lit = vec![0; sugar_vision::FRAME_BYTES];
        for y in 620..680 {
            for x in 845..965 {
                let i = (y * 1280 + x) * 4;
                let rgb = if (870..910).contains(&x) && (640..660).contains(&y) {
                    [242, 240, 245]
                } else {
                    [165, 45, 138]
                };
                lit[i..i + 3].copy_from_slice(&rgb);
            }
        }
        let lit_frame = RgbaFrame::new(lit).unwrap();
        let lit_img = site_image(
            OcrSite::SortieEnterButton,
            lit_frame.view(Rotation::Normal, None).crop(rect).unwrap(),
        );
        assert_eq!(lit_img.get_pixel(10, 10).0, [20, 20, 28]);
        assert_eq!(lit_img.get_pixel(80, 60).0, [248, 248, 248]);

        // Gray/disabled pill stays untouched.
        let mut gray = vec![0; sugar_vision::FRAME_BYTES];
        for y in 620..680 {
            for x in 845..965 {
                let i = (y * 1280 + x) * 4;
                gray[i..i + 3].copy_from_slice(&[92, 92, 96]);
            }
        }
        let gray_frame = RgbaFrame::new(gray).unwrap();
        let gray_img = site_image(
            OcrSite::SortieEnterButton,
            gray_frame.view(Rotation::Normal, None).crop(rect).unwrap(),
        );
        assert_eq!(gray_img.get_pixel(10, 10).0, [92, 92, 96]);
    }

    const SITES: [(OcrSite, bool); 9] = [
        (OcrSite::CrystalDialog, false),
        (OcrSite::CodexConfirmation, false),
        (OcrSite::MaskEngravingReceipt, false),
        (OcrSite::EventTitle, false),
        (OcrSite::FreeEquipmentRefresh, false),
        (OcrSite::MemoryTitle, false),
        (OcrSite::MemoryRefreshCount, true),
        (OcrSite::ShopCredits, true),
        (OcrSite::S1TabooTitle, false),
    ];

    #[test]
    fn large_confirmation_crops_keep_source_resolution() {
        let frame = RgbaFrame::new(vec![0; sugar_vision::FRAME_BYTES]).unwrap();
        let pixels = frame.view(Rotation::Normal, None);
        let crop = pixels
            .crop(Rect {
                x: 270,
                y: 146,
                w: 740,
                h: 480,
            })
            .unwrap();
        for site in [OcrSite::CrystalDialog, OcrSite::CodexConfirmation] {
            let prepared = site_image(site, crop);
            assert_eq!(prepared.dimensions(), (740, 480));
            assert_eq!(
                detector_tensor(&prepared, None, None).shape,
                [1, 3, 480, 736]
            );
        }
    }

    fn carried_lines(text: &[&str]) -> Vec<OcrLine> {
        text.iter()
            .map(|text| OcrLine {
                text: (*text).to_owned(),
                rect: Some([1.0, 2.0, 3.0, 4.0]),
            })
            .collect()
    }

    #[test]
    fn probes_prepare_legacy_scale_and_use_bgr_tensors() {
        let pixels = [255, 128, 0, 255].repeat(1280 * 720);
        let frame = RgbaFrame::new(pixels).unwrap();
        let crop = frame
            .view(Rotation::Normal, None)
            .crop(Rect {
                x: 5,
                y: 7,
                w: 24,
                h: 18,
            })
            .unwrap();
        for (site, numeric) in SITES {
            let prepared = site_image(site, crop);
            assert_eq!(
                prepared.dimensions(),
                if numeric {
                    (280, 160)
                } else if site == OcrSite::MaskEngravingReceipt {
                    (24, 18)
                } else {
                    (48, 36)
                }
            );
            let area = prepared.width() as usize * prepared.height() as usize;
            let tensor =
                detector_tensor(&prepared, Some(prepared.width()), Some(prepared.height()));
            assert_eq!(tensor.data[0], -0.485 / 0.229);
            assert!((tensor.data[area] - (128.0 / 255.0 - 0.456) / 0.224).abs() < 1.0e-6);
            assert_eq!(tensor.data[area * 2], (1.0 - 0.406) / 0.225);
            let box_ = TextBox {
                left: prepared.width() / 4,
                top: prepared.height() / 2,
                right: prepared.width() / 2,
                bottom: prepared.height(),
            };
            assert_eq!(box_.crop_local(&prepared, crop), [6.0, 9.0, 12.0, 18.0]);
            let rec = recognizer_tensor(&prepared, box_, Some(320), 48);
            assert_eq!(rec.shape, [1, 3, 48, 320]);
            assert_eq!(rec.data[0], -1.0);
            assert_eq!(rec.data[319], 0.0);
            assert_eq!(rec.data[2 * 48 * 320], 1.0);
            if !numeric {
                assert_eq!(
                    site_result(site, carried_lines(&[" 繁體 "])),
                    Some(OcrResult::Text(carried_lines(&[" 繁體 "])))
                );
            }
        }
    }

    #[test]
    fn heatmap_rejects_unread_shapes_and_locates_two_text_boxes() {
        let (width, height) = (40, 16);
        let mut heat = vec![0.0; width * height];
        for y in 2..8 {
            for x in 3..11 {
                heat[y * width + x] = 0.80;
            }
        }
        for y in 4..10 {
            for x in 23..34 {
                heat[y * width + x] = 0.95;
            }
        }
        for y in 11..15 {
            for x in 2..8 {
                heat[y * width + x] = 0.40;
            }
        }
        let shape = [1, 1, height as i64, width as i64];
        let boxes = detector_boxes(&shape, &heat, (80, 32)).unwrap();
        assert_eq!(
            boxes,
            [
                TextBox {
                    left: 0,
                    top: 0,
                    right: 28,
                    bottom: 22
                },
                TextBox {
                    left: 40,
                    top: 2,
                    right: 74,
                    bottom: 26
                },
            ]
        );
        heat[2 * width + 3] = 1.0 + f32::EPSILON;
        assert_eq!(detector_boxes(&shape, &heat, (80, 32)), Some(boxes));
        heat[0] = 1.01;
        assert!(detector_boxes(&shape, &heat, (80, 32)).is_none());
        assert!(detector_boxes(&[1, 2, 16, 40], &heat, (80, 32)).is_none());
        heat[0] = f32::NAN;
        assert!(detector_boxes(&shape, &heat, (80, 32)).is_none());
    }

    #[test]
    fn ctc_respects_blank_duplicates_and_pinned_confidence() {
        let symbols: Vec<String> = ["", "記", "憶"].into_iter().map(str::to_owned).collect();
        let data = [
            0.05, 0.90, 0.05, 0.04, 0.91, 0.05, 0.90, 0.05, 0.05, 0.05, 0.90, 0.05, 0.04, 0.04,
            0.92,
        ];
        let (text, confidence) = decode_ctc(&[1, 5, 3], &data, &symbols).unwrap();
        assert_eq!(text, "記記憶");
        assert!((confidence - (0.90 + 0.90 + 0.92) / 3.0).abs() < 1.0e-6);
        assert!(confidence >= MIN_CONFIDENCE);
        let (_, confidence) = decode_ctc(&[1, 1, 3], &[0.1, 0.8, 0.1], &symbols).unwrap();
        assert!(confidence < MIN_CONFIDENCE);
        let (text, confidence) = decode_ctc(&[1, 1, 3], &[0.0, -1.0, 7.0], &symbols).unwrap();
        assert_eq!(text, "憶");
        assert!(confidence > 0.99);
        assert!(decode_ctc(&[1, 1, 4], &[0.1, 0.8, 0.1], &symbols).is_none());
        assert!(decode_ctc(&[1, 1, 3], &[1.0, 0.0, 0.0], &symbols).is_none());
    }

    #[test]
    fn ctc_reduction_preserves_ties_invalid_rows_and_threshold_edges() {
        assert_eq!(peak(&[0.0, 0.5, 0.5]), Some((1, 0.5, true)));
        assert_eq!(peak(&[-0.0, 0.0]), Some((0, -0.0, true)));
        assert_eq!(peak(&[0.0, -1.0, 2.0]), Some((2, 2.0, false)));
        for invalid in [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(peak(&[1.0, 0.0, invalid]), None);
        }
        for classes in [6906, 18385] {
            let mut symbols = vec![String::new(); classes];
            symbols[classes - 1] = "尾".into();
            let mut data = vec![0.0; classes * 3];
            data[0] = 1.0;
            for delta in [-1, 0, 1] {
                let score = f32::from_bits(MIN_CONFIDENCE.to_bits().wrapping_add_signed(delta));
                data[classes] = 1.0 - score;
                data[classes * 2 - 1] = score;
                data[classes * 3 - 1] = 1.0;
                assert_eq!(
                    decode_ctc(&[1, 3, classes as i64], &data, &symbols),
                    Some(("尾".into(), score))
                );
            }
        }
    }

    #[test]
    fn numeric_sites_reject_malformed_or_ambiguous_values() {
        let mut boxes = carried_lines(&[" 02 / ", " 9 "]);
        boxes[1].rect = Some([4.0, 2.0, 6.0, 4.0]);
        assert_eq!(
            site_result(OcrSite::MemoryRefreshCount, boxes.clone()),
            Some(OcrResult::Number(2))
        );
        for invalid in [Some([4., 8., 6., 10.]), Some([0., 2., 1., 4.]), None] {
            boxes[1].rect = invalid;
            assert_eq!(
                site_result(OcrSite::MemoryRefreshCount, boxes.clone()),
                None
            );
        }
        assert_eq!(
            site_result(OcrSite::MemoryRefreshCount, carried_lines(&["0 / 8"])),
            Some(OcrResult::Number(0))
        );
        for (ratio, expected) in [("5/5", 5), ("6/6", 6)] {
            assert_eq!(
                site_result(OcrSite::MemoryRefreshCount, carried_lines(&[ratio])),
                Some(OcrResult::Number(expected))
            );
        }
        for invalid in [
            "9 / 8", "1/0", "1/001", "1/03", "1/100", "１/２", "1/2/3", "PT 1/2", "1 2/3",
        ] {
            assert_eq!(
                ratio::parse(invalid, ratio::COUNT_DIGITS),
                None,
                "{invalid}"
            );
        }
        for mixed in [&["1", "2/30"][..], &["1/2", "3"], &["1/2", "/3"]] {
            assert_eq!(
                site_result(OcrSite::MemoryRefreshCount, carried_lines(mixed)),
                None,
                "unrelated number boxes must not form a ratio: {mixed:?}"
            );
        }
        assert_eq!(
            site_result(OcrSite::ShopCredits, carried_lines(&[" 1, ", " 234 "])),
            Some(OcrResult::Number(1234))
        );
        for invalid in [
            "45PT",
            "123 456",
            "1,23",
            "1, 234",
            "1000,000",
            "10,",
            "4,294,967,296",
        ] {
            assert_eq!(credits(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn memory_title_strips_blue_glow_halo_without_touching_white_titles() {
        let area = Rect {
            x: 10,
            y: 10,
            w: 40,
            h: 20,
        };
        let mut rgba = vec![0; sugar_vision::FRAME_BYTES];
        for y in area.y..area.y + area.h {
            for x in area.x..area.x + area.w {
                let i = ((y * 1280 + x) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[27, 64, 249]);
            }
        }
        for y in area.y + 5..area.y + 15 {
            for x in area.x + 5..area.x + 15 {
                let i = ((y * 1280 + x) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[139, 232, 255]);
            }
        }
        let frame = RgbaFrame::new(rgba).unwrap();
        let crop = frame.view(Rotation::Normal, None).crop(area).unwrap();
        let prepared = site_image(OcrSite::MemoryTitle, crop);
        assert!(prepared.get_pixel(2, 2).0[2] < 40, "halo darkened");
        assert!(prepared.get_pixel(20, 20).0[0] >= 220, "stroke core whitened");
    }
}
