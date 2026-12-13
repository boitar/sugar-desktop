//! Replay the portable OCR provider on two pairs of consecutive shop screenshots.
use std::{env, fs, path::PathBuf};
use sugar_ocr_onnx::LocalOcr;
mod ocr_fixture;
use sugar_vision::{
    Crop, FRAME_BYTES, OcrProvider, OcrResult, OcrSite, Rect, RgbaFrame, Rotation, WIDTH,
};

// The refresh counter and the fitted second-slot title in the recorded shop frames.
const REFRESH: Rect = Rect {
    x: 267,
    y: 652,
    w: 158,
    h: 37,
};
const TITLE: Rect = Rect {
    x: 342,
    y: 484,
    w: 144,
    h: 24,
};

#[test]
fn shop_crop_key_keeps_low_bits_and_separates_directions() {
    let mut pixels = vec![0; FRAME_BYTES];
    let frame = RgbaFrame::new(pixels.clone()).unwrap();
    let hash = |frame: &RgbaFrame, rotation| {
        frame
            .view(rotation, None)
            .crop(REFRESH)
            .unwrap()
            .content_hash()
    };
    let key = hash(&frame, Rotation::Normal);
    // Identical raw rows are not sufficient when the sampling direction changes.
    assert_ne!(key, hash(&frame, Rotation::Reversed));
    let last = (REFRESH.y + REFRESH.h - 1) * WIDTH + REFRESH.x + REFRESH.w - 1;
    pixels[(last as usize + 1) * 4] = 1;
    let outside = RgbaFrame::new(pixels.clone()).unwrap();
    assert_eq!(key, hash(&outside, Rotation::Normal));
    pixels[last as usize * 4] = 1;
    let inside = RgbaFrame::new(pixels).unwrap();
    assert_ne!(key, hash(&inside, Rotation::Normal));
}

fn portable_provider() -> LocalOcr {
    let directml = env::var("SUGAR_AUDIT_DIRECTML").as_deref() == Ok("1");
    let config = ocr_fixture::models();
    let ocr = LocalOcr::load(&config);
    let backend = ocr
        .backend_name()
        .unwrap_or_else(|| panic!("{:?}", ocr.unavailable_reason()));
    println!("OCR backend: {backend}");
    if directml {
        assert_eq!(backend, "DirectML + CPU");
    } else {
        assert_eq!(backend, "CPU");
    }
    ocr
}

fn check_fresh_then_cached(ocr: &LocalOcr, site: OcrSite, crop: Crop<'_>, expected: &str) {
    let before = ocr.cache_stats();
    let fresh = ocr.infer(site, crop).unwrap();
    assert_eq!(ocr.cache_stats().misses, before.misses + 1, "{site:?}");
    let Some(OcrResult::Text(lines)) = &fresh else {
        panic!("expected {expected:?}, got {fresh:?}");
    };
    assert_eq!(lines.len(), 1, "{site:?}: {lines:?}");
    assert_eq!(lines[0].text.replace('：', ":"), expected, "{site:?}");
    assert_eq!(ocr.recognize(site, crop), fresh);
    let after = ocr.cache_stats();
    assert_eq!(after.hits, before.hits + 1);
    assert_eq!(after.misses, before.misses + 1);
}

#[test]
#[ignore = "requires portable OCR files and SUGAR_AUDIT_CACHE_PAIRS with refresh and gear path pairs"]
fn shop_counter_and_dim_title_reread_changed_pixels() {
    #[derive(serde::Deserialize)]
    struct Pairs {
        refresh: [PathBuf; 2],
        gear: [PathBuf; 2],
    }
    let manifest = env::var_os("SUGAR_AUDIT_CACHE_PAIRS").expect("set SUGAR_AUDIT_CACHE_PAIRS");
    let pairs: Pairs = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    let ocr = portable_provider();
    for (paths, site, area, expected) in [
        (
            pairs.refresh,
            OcrSite::ShopFreeRefreshCount,
            REFRESH,
            ["剩余次数:3次", "剩余次数:2次"],
        ),
        // Same perceptual hash. The older recognizer dropped 力 in the first frame.
        (pairs.gear, OcrSite::ItemTitle, TITLE, ["魔力蓝宝石"; 2]),
    ] {
        let [first, second] = paths.map(|path| {
            let pixels = image::open(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .into_rgba8();
            assert_eq!(pixels.dimensions(), (1280, 720));
            RgbaFrame::new(pixels.into_raw()).unwrap()
        });
        let a = first.view(Rotation::Normal, None).crop(area).unwrap();
        let b = second.view(Rotation::Normal, None).crop(area).unwrap();
        assert_ne!(a.content_hash(), b.content_hash());
        check_fresh_then_cached(&ocr, site, a, expected[0]);
        check_fresh_then_cached(&ocr, site, b, expected[1]);

        // Both transforms cancel visually, but the direction must break cache reuse.
        let reversed = second.reversed();
        let rotated = reversed.view(Rotation::Reversed, None).crop(area).unwrap();
        check_fresh_then_cached(&ocr, site, rotated, expected[1]);
        ocr.clear_cache();
        assert_eq!(ocr.cache_stats().entries, 0);
        check_fresh_then_cached(&ocr, site, b, expected[1]);
    }
}
