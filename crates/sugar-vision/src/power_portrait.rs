//! S3 mask cards keep the same inner portrait when the selected border lights up.
use crate::{Pixels, Rect};
use sugar_core::mask_portrait::MaskPortrait;

/// `center` is the logical x coordinate of the card, not the portrait.
pub(crate) fn portrait(pixels: Pixels<'_>, center: i32) -> Option<MaskPortrait> {
    let crop = pixels.crop(Rect {
        x: center.checked_sub(197)?,
        y: 181,
        w: 32,
        h: 32,
    })?;
    const SAMPLES: [i32; 4] = [4, 12, 20, 28];
    MaskPortrait::from_samples(std::array::from_fn(|i| {
        crop.rgb(SAMPLES[i % 4], SAMPLES[i / 4])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FRAME_BYTES, RgbaFrame, Rotation};
    use std::{
        env, fs,
        path::{Path, PathBuf},
    };
    use sugar_core::mask_portrait::aligned_pair;

    const THREE: [i32; 3] = [292, 662, 1032];
    const TWO: [i32; 2] = [477, 847];

    #[test]
    fn rejects_an_exclusion_even_between_samples() {
        let mut bytes = vec![0; FRAME_BYTES];
        let left = (TWO[0] - 197) as usize;
        for y in 181..213 {
            for x in left..left + 16 {
                let offset = (y * 1280 + x) * 4;
                bytes[offset..offset + 3].fill(235);
            }
        }
        let frame = RgbaFrame::new(bytes).unwrap();
        let view = frame.view(Rotation::Normal, None);
        assert!(portrait(view, TWO[0]).is_some());
        assert!(portrait(view, TWO[1]).is_none());
        let occluded = Rect {
            x: left as i32,
            y: 181,
            w: 1,
            h: 1,
        };
        assert!(portrait(frame.view(Rotation::Normal, Some(occluded)), TWO[0]).is_none());
    }

    struct Face {
        sample: MaskPortrait,
        rgb: Vec<u8>,
    }

    fn read<const N: usize>(path: &Path, centers: [i32; N]) -> [Face; N] {
        let image = image::open(path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
            .into_rgba8();
        assert_eq!(image.dimensions(), (1280, 720));
        let frame = RgbaFrame::new(image.into_raw()).unwrap();
        let pixels = frame.view(Rotation::Normal, None);
        centers.map(|center| Face {
            sample: portrait(pixels, center)
                .unwrap_or_else(|| panic!("{} x={center}", path.display())),
            rgb: (181..213)
                .flat_map(|y| {
                    (center - 197..center - 165).flat_map(move |x| pixels.absolute(x, y).unwrap())
                })
                .collect(),
        })
    }

    // Independent reference: every RGB channel of all 1024 pixels, MAE <= 2.
    fn dense_match(anchors: &[Face; 3], card: &Face) -> Option<usize> {
        let mut matches = anchors.iter().enumerate().filter(|(_, candidate)| {
            let distance: usize = candidate
                .rgb
                .iter()
                .zip(&card.rgb)
                .map(|(a, b)| usize::from(a.abs_diff(*b)))
                .sum();
            distance <= 2 * 32 * 32 * 3
        });
        let first = matches.next()?.0;
        matches.next().is_none().then_some(first)
    }

    fn compare(anchors: &[Face; 3], pair: &[Face; 2], path: &Path) -> [usize; 2] {
        let refs = anchors.each_ref().map(|a| a.sample);
        let [a, b] = pair.each_ref().map(|a| a.sample);
        let expected = pair
            .each_ref()
            .map(|card| dense_match(anchors, card).unwrap());
        assert_eq!(
            aligned_pair(&refs, &[a, b]),
            Some(expected),
            "{}",
            path.display()
        );
        for negative in [[a, a], [b, b], [b, a]] {
            assert_eq!(aligned_pair(&refs, &negative), None, "{}", path.display());
        }
        expected
    }

    fn root() -> PathBuf {
        env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT")
            .expect("set SUGAR_AUDIT_ASCRIPT_ROOT")
            .into()
    }

    #[test]
    #[ignore = "requires archived three-card, two-card and selected CN captures"]
    fn known_top_and_middle_pair_survives_highlighting() {
        let base = root().join("checks/evidence/679ae08e91cd/s3-material-collection");
        for (three, dir, pair, selected) in [
            (
                "psionic-attack-body10-1794816309/before",
                "hunter-skill03-1794816564",
                "before",
                "selected",
            ),
            (
                "mask-three-class-1794803411/refresh3",
                "mask-three-class-1794803936",
                "body14",
                "selected14",
            ),
            (
                "psionic-bodies-1794808586/r3-known-before-select",
                "front-atk-body-1794810174",
                "before",
                "selected",
            ),
        ] {
            let anchors = read(&base.join(format!("{three}.png")), THREE);
            for image in [pair, selected] {
                let path = base.join(dir).join(format!("{image}.png"));
                assert_eq!(compare(&anchors, &read(&path, TWO), &path), [0, 1]);
            }
        }
    }

    #[test]
    #[ignore = "requires the O3 CN per-image.tsv and its original screenshots"]
    fn compact_samples_match_full_crops_on_frozen_o3_boards() {
        // The same collection directory is a visual comparison group only.
        // It is not proof that these boards belong to the same run.
        let source = root();
        let tsv = fs::read_to_string(env::var_os("SUGAR_O3_CN_TSV").expect("set SUGAR_O3_CN_TSV"))
            .unwrap();
        let mut frames: Vec<_> = tsv
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                if fields[3] != "57" {
                    return None;
                }
                let record: serde_json::Value =
                    serde_json::from_str(&fields[10].trim_matches('"').replace("\"\"", "\""))
                        .unwrap();
                Some((source.join(fields[1]), record["two_card_bodies"].is_array()))
            })
            .collect();
        frames.sort_unstable();
        let mut anchors = None;
        let (mut triples, mut missing, mut top_bottom, mut middle_bottom) = (0, 0, 0, 0);
        for (path, is_pair) in &frames {
            if !is_pair {
                triples += 1;
                anchors = Some((path.parent(), read(path, THREE)));
                continue;
            }
            let pair = read(path, TWO);
            let Some((_, refs)) = anchors.as_ref().filter(|(dir, _)| *dir == path.parent()) else {
                missing += 1;
                continue;
            };
            match compare(refs, &pair, path) {
                [0, 2] => top_bottom += 1,
                [1, 2] => middle_bottom += 1,
                _ => panic!("unexpected ordering on {}", path.display()),
            }
        }
        assert_eq!(
            [triples, missing, top_bottom, middle_bottom],
            [54, 39, 91, 44]
        );
    }
}
