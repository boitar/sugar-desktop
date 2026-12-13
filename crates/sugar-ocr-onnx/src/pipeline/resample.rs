//! Separable RGB sampling for OCR. Keep one vertical row instead of an entire
//! floating point image. Filter order and byte rounding are part of the model input.
use super::TextBox;
use image::RgbImage;
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) enum Filter {
    CatmullRom,
    Triangle,
}

// Each output coordinate uses a contiguous interval of the original image.
struct Axis {
    spans: Vec<(usize, Range<usize>)>,
    weights: Vec<f32>,
}

impl Axis {
    fn new(origin: u32, len: u32, output: u32, filter: Filter) -> Self {
        let ratio = len as f32 / output as f32;
        let scale = ratio.max(1.0);
        let radius = scale
            * match filter {
                Filter::CatmullRom => 2.0,
                Filter::Triangle => 1.0,
            };
        let mut spans = Vec::with_capacity(output as usize);
        let mut weights = Vec::new();
        for i in 0..output {
            let center = (i as f32 + 0.5) * ratio;
            let first = (center - radius).floor() as u32;
            let end = ((center + radius).ceil() as u32).min(len);
            let start = weights.len();
            let mut sum = 0.0;
            for j in first..end {
                let x = ((j as f32 - (center - 0.5)) / scale).abs();
                let w = match filter {
                    Filter::Triangle => (1.0 - x).max(0.0),
                    Filter::CatmullRom if x < 1.0 => {
                        (9.0 * x.powi(3) - 15.0 * x.powi(2) + 6.0) / 6.0
                    }
                    Filter::CatmullRom if x < 2.0 => {
                        (-3.0 * x.powi(3) + 15.0 * x.powi(2) - 24.0 * x + 12.0) / 6.0
                    }
                    Filter::CatmullRom => 0.0,
                };
                sum += w;
                weights.push(w);
            }
            for w in &mut weights[start..] {
                *w /= sum;
            }
            spans.push(((origin + first) as usize, start..weights.len()));
        }
        Self { spans, weights }
    }

    fn iter(&self) -> impl Iterator<Item = (usize, &[f32])> {
        self.spans
            .iter()
            .map(|(first, range)| (*first, &self.weights[range.clone()]))
    }
}

// Saturating byte conversion clips negative lobes and highlights. Adding
// half before truncation is exact in the useful range, except just below
// 0.5 where the sum can round to 1.0. Preserve the platform's round there.
fn byte(value: f32) -> u8 {
    if value > 0.0 && value < 0.5 {
        value.round() as u8
    } else {
        (value + 0.5) as u8
    }
}

pub(super) fn rgb(
    source: &RgbImage,
    area: TextBox,
    width: u32,
    height: u32,
    filter: Filter,
) -> RgbImage {
    let mut output = RgbImage::new(width, height);
    let xs = Axis::new(0, area.width(), width, filter);
    let ys = Axis::new(area.top, area.height(), height, filter);
    let stride = source.width() as usize * 3;
    let mut row = vec![0.0; area.width() as usize * 3];
    for ((first, weights), dest) in ys.iter().zip(output.rows_mut()) {
        row.fill(0.0);
        for (dy, &weight) in weights.iter().enumerate() {
            let start = (first + dy) * stride + area.left as usize * 3;
            let bytes = &source.as_raw()[start..start + row.len()];
            for (v, &b) in row.iter_mut().zip(bytes) {
                *v += f32::from(b) * weight;
            }
        }
        for ((first, weights), pixel) in xs.iter().zip(dest) {
            let mut rgb = [0.0; 3];
            for (px, &weight) in row[first * 3..].as_chunks::<3>().0.iter().zip(weights) {
                for c in 0..3 {
                    rgb[c] += px[c] * weight;
                }
            }
            pixel.0 = rgb.map(byte);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::{self, FilterType};

    #[test]
    fn byte_conversion_preserves_half_steps_and_clipping() {
        for n in -64..=320 {
            let halfway = std::hint::black_box(n as f32 + 0.5);
            for v in [halfway.next_down(), halfway, halfway.next_up()] {
                assert_eq!(byte(v), v.round() as u8, "input {v:?}");
            }
        }
    }

    #[test]
    fn matches_reference_pixel_for_pixel_including_crop_edges() {
        let mut seed = 91_u32;
        for (w, h, target_w, target_h) in [
            (1, 1, 8, 3),
            (1, 7, 3, 4),
            (4, 1, 1, 1),
            (5, 6, 5, 6),
            (37, 17, 74, 34),
            (297, 98, 594, 196),
            (44, 32, 280, 160),
            (594, 196, 608, 192),
            (740, 480, 736, 480),
            (316, 1080, 288, 960),
            (176, 37, 229, 48),
            (554, 52, 512, 48),
            (337, 222, 31, 7),
        ] {
            let source = RgbImage::from_fn(w + 9, h + 7, |_, _| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let [_, r, g, b] = seed.to_le_bytes();
                image::Rgb([r, g, b])
            });
            let area = TextBox {
                left: 5,
                top: 3,
                right: w + 5,
                bottom: h + 3,
            };
            let crop = imageops::crop_imm(&source, 5, 3, w, h).to_image();
            for (filter, reference) in [
                (Filter::Triangle, FilterType::Triangle),
                (Filter::CatmullRom, FilterType::CatmullRom),
            ] {
                let expected = imageops::resize(&crop, target_w, target_h, reference);
                let actual = rgb(&source, area, target_w, target_h, filter);
                let mismatch = expected
                    .as_raw()
                    .iter()
                    .zip(actual.as_raw())
                    .position(|(a, b)| a != b);
                assert_eq!(
                    mismatch, None,
                    "{w}x{h} -> {target_w}x{target_h} {reference:?}"
                );
            }
        }
    }
}
