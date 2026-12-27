use std::{fs, path::Path, sync::Arc};

use image::imageops::FilterType;
use sha2::{Digest, Sha256};
use sugar_assets::Assets;
use sugar_core::{
    EventQuotas, GearSlot, GoalActor, GoalConfig, GoalLedger, GoalName, GoalSection, LogicalPoint,
    PageId,
    codex_affixes::{AffixExclusions, AffixFamily, VisibleAffix},
    modal::ModalMeaning,
    round::RoundConfig,
    route_map::FloorProgress,
};
use sugar_ocr_onnx::{
    DETECTOR_FILE, DICTIONARY_FILE, LocalOcr, ModelConfig, ModelHashes, RECOGNIZER_FILE,
    RUNTIME_FILE,
};
use sugar_vision::{
    Config, OcrProvider, Recognizer, RgbaFrame, Session, m3_evidence::RoundVisionContext,
};

fn sha256_file(path: &Path) -> [u8; 32] {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    Sha256::digest(&bytes).into()
}

fn load_frame_1280x720(path: &str) -> RgbaFrame {
    let img = image::open(path).unwrap_or_else(|e| panic!("open {path}: {e}"));
    let rgba = if img.width() == 1280 && img.height() == 720 {
        img.to_rgba8()
    } else {
        img.resize_exact(1280, 720, FilterType::Triangle).to_rgba8()
    };
    RgbaFrame::new(rgba.into_raw()).expect("1280x720 rgba")
}

#[test]
#[ignore = "requires local E:\\gua\\czn\\Sugar-TW-dev ONNX models and S6 live captures"]
fn verify_s6_live_captures_with_real_onnx_ocr() {
    let model_dir = Path::new(r"E:\gua\czn\Sugar-TW-dev\models\ppocr");
    let model_cfg = ModelConfig::from_directory(
        model_dir,
        ModelHashes {
            detector: sha256_file(&model_dir.join(DETECTOR_FILE)),
            recognizer: sha256_file(&model_dir.join(RECOGNIZER_FILE)),
            dictionary: sha256_file(&model_dir.join(DICTIONARY_FILE)),
            runtime: sha256_file(&model_dir.join(RUNTIME_FILE)),
        },
    );
    let ocr = LocalOcr::load(&model_cfg);
    assert!(
        ocr.available(),
        "OCR failed to load: {:?}",
        ocr.unavailable_reason()
    );
    println!("OCR loaded: {:?}", ocr.backend_name());

    let zip_bytes = fs::read(r"E:\gua\czn\tw-data\out\runtime-data.zip").expect("runtime zip");
    let assets = Arc::new(Assets::from_runtime_zip(&zip_bytes).expect("parse runtime zip"));
    let recognizer = Recognizer::from_shared(assets, None).expect("recognizer");
    let vision = Config {
        locale: Some("zh-TW".into()),
        farming_mode: true,
        season: Some(6),
    };
    let mut round_cfg = RoundConfig::default();
    recognizer.configure_round(&mut round_cfg);
    let goals = GoalLedger::new(GoalConfig {
        actor: GoalActor::Middle,
        section: GoalSection::default(),
        opening_chapter: false,
        linked_s3: false,
        targets: Vec::new(),
        quotas: EventQuotas::default(),
    });

    let run = |name: &str, path: &str| {
        let frame = load_frame_1280x720(path);
        let mut session = Session::default();
        let rec = recognizer.read_live(&frame, &mut session, &vision, &ocr);
        let obs = recognizer.round_observation(
            &frame,
            &vision,
            &rec,
            RoundVisionContext {
                config: &round_cfg,
                goals: &goals,
                generation: 1,
                ocr: Some(&ocr),
                skip_confirmation_ocr: false,
                expects_free_equipment: false,
            },
        );
        println!(
            "[{name}] page={} ({:?}) subtype={:?} proof={:?} markers={}",
            rec.frame.page_id,
            PageId::from_raw(rec.frame.page_id),
            rec.frame.subtype,
            rec.proof,
            serde_json::to_string(&rec.frame.markers).unwrap_or_default()
        );
        (rec, obs)
    };

    // 1. S6 Dish Bookmark (optional if old automatic diagnostic was pruned)
    let dish_path = r"E:\gua\czn\Sugar-TW-dev\diagnostics\automatic\33ea7dfe3cc3d0569571aadd153d9b09\frame-02.png";
    if Path::new(dish_path).exists() {
        let (rec, obs) = run("dish_bookmark", dish_path);
        assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
        assert!(obs.season.s6.dish_bookmark, "dish_bookmark should be true");
    }

    // 2. S6 Gathering Action (clean 1280x720, optional if pruned)
    let gather_clean = r"E:\gua\czn\Sugar-TW-dev\diagnostics\automatic\14eb2069c6a014c1dc4a59c485b48e0d\frame-02.png";
    if Path::new(gather_clean).exists() {
        let (rec, obs) = run("gathering_clean", gather_clean);
        assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
        assert_eq!(obs.season.s6.gathering_ready, Some(false));
    }

    // 3. S6 Gathering Action (live 1920x1080 with MuMu toast banner)
    let (rec, obs) = run("gathering_live_toast", r"E:\gua\czn\tw-data\fixtures\s6\s6_b2_live.png");
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(obs.season.s6.gathering_ready, Some(false));

    // 4. S6 Gathering Loot Notice ("獲得道具")
    let (rec, _) = run("gather_loot", r"E:\gua\czn\tw-data\fixtures\s6\s6_after_gather_pick.png");
    assert_eq!(rec.frame.page_id, PageId::Notice.raw());

    // 5. S6 Dispatch Support Station ("派遣支援所")
    let (rec, obs) = run(
        "dispatch_station",
        r"E:\gua\czn\tw-data\fixtures\s6\dispatch_station.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Safety.raw());
    assert_eq!(obs.route.safety.shop_present, Some(true));
    assert_eq!(obs.route.safety.shop_point, Some(LogicalPoint::new(465, 97)));

    // 6. Chained Unique Card Confirmation Modal
    let (rec, obs) = run(
        "unique_card_modal",
        r"E:\gua\czn\tw-data\fixtures\s6\unique_card_modal.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Confirmation.raw());
    println!("  modal={:?}", obs.common.modal);
    assert_eq!(obs.common.modal.ocr_meaning, Some(ModalMeaning::RewardMemoryLimit));

    // 7. S6 SeasonActivity Hub
    let (rec, _) = run("s6_hub", r"E:\gua\czn\tw-data\fixtures\s6\s6_after_wp1.png");
    assert_eq!(rec.frame.page_id, PageId::SeasonActivity.raw());

    // 8. S6 Dispatch Support Station post-rest orange exit ("▷ 派遣支援")
    let (rec, obs) = run(
        "dispatch_station_exit",
        r"E:\gua\czn\tw-data\fixtures\s6\dispatch_station_exit.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Safety.raw());
    assert!(obs.route.safety.exit_ready, "dispatch_station_exit should have exit_ready=true");
    assert_eq!(obs.route.safety.shop_present, Some(true));
    assert_eq!(obs.route.safety.shop_point, Some(LogicalPoint::new(465, 97)));

    // 9. S6 Dispatch Support Station post-rest with gold flash pickup
    let (rec, obs) = run(
        "dispatch_station_exit_gold",
        r"E:\gua\czn\tw-data\fixtures\s6\dispatch_station_exit_gold.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Safety.raw());
    assert!(obs.route.safety.exit_ready, "dispatch_station_exit_gold should have exit_ready=true");

    // 10. S6 Elite 3-card Gathering Action ("採集行動")
    let (rec, obs) = run("gathering_elite_3card", r"E:\gua\czn\tw-data\fixtures\s6\s6_gather_loop.png");
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(obs.season.s6.gathering_ready, Some(false));

    // 11. S6 Dispatch Support 3-card Mission Select ("派遣支援")
    let (rec, obs) = run(
        "dispatch_mission_select",
        r"E:\gua\czn\tw-data\fixtures\s6\dispatch_mission_select.png",
    );
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(rec.frame.subtype, Some(3));
    assert_eq!(obs.season.s6.gathering_ready, Some(false));

    // 12. S6 End-of-Run Save Materials unselected ("選擇保存材料 (0/2)")
    let (rec, obs) = run("save_materials_unselected", r"E:\gua\czn\tw-data\fixtures\s6\s6_end_of_run.png");
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(rec.frame.subtype, Some(4));
    assert_eq!(obs.season.s6.save_materials_ready, Some(false));

    // 13. S6 End-of-Run Save Materials selected ("選擇保存材料 (2/2)" + orange 決定)
    let (rec, obs) = run(
        "save_materials_selected",
        r"E:\gua\czn\tw-data\fixtures\s6\s6_save_mat_selected.png",
    );
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(rec.frame.subtype, Some(4));
    assert_eq!(obs.season.s6.save_materials_ready, Some(true));

    // 14. S6 Right-shifted Mission Complete Notice ("完成任務" + "點擊畫面可關閉視窗。")
    let (rec, _) = run(
        "mission_complete_notice",
        r"E:\gua\czn\tw-data\fixtures\s6\mission_complete_notice.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Notice.raw());

    // 15. S6 Floor 2 linear-segment Expanded Map route survey (peak=7, start pin at (0, 4))
    let map_frame = load_frame_1280x720(r"E:\gua\czn\tw-data\fixtures\s6\s6_floor2_map.png");
    let mut map_session = Session::default();
    let map_rec = recognizer.read_live(&map_frame, &mut map_session, &vision, &ocr);
    let (view, _rot) = recognizer
        .route_survey_view(&map_frame, &map_rec, Some(6), &mut map_session)
        .expect("S6 Floor 2 linear route survey should decode");
    println!(
        "[s6_floor2_map] start={:?} cols={} links={}",
        view.start,
        view.columns.len(),
        view.links.len()
    );
    assert_eq!(view.start, Some((0, 4)));
    assert!(view.columns.len() >= 5);

    // 16. Verify S6 event-exclusive GearRouteProfiles are loaded from runtime-data.zip
    let profiles = &round_cfg.routes.gear_profiles.items;
    let ember = profiles
        .get(&(GearSlot::Weapon, GoalName::from("不熄之余烬")))
        .expect("不熄之余烬 profile");
    assert!(ember.event && ember.event_only);
    assert_eq!(ember.start, Some(FloorProgress::Second));
    assert_eq!(ember.finish, Some(FloorProgress::Third));

    let cell = profiles
        .get(&(GearSlot::Armor, GoalName::from("初生的细胞")))
        .expect("初生的细胞 profile");
    assert!(cell.event && cell.event_only);
    assert_eq!(cell.start, Some(FloorProgress::Third));
    assert_eq!(cell.finish, Some(FloorProgress::BeforeFinalBoss));

    let echo = profiles
        .get(&(GearSlot::Accessory, GoalName::from("森林回声")))
        .expect("森林回声 profile");
    assert!(echo.event && echo.event_only);
    assert_eq!(echo.start, Some(FloorProgress::Third));
    assert_eq!(echo.finish, Some(FloorProgress::BeforeFinalBoss));

    // 17. S6 2-card Food/Ego skill picker ("請選擇功能。", no confirm button -> tap right card directly)
    let (rec, obs) = run(
        "s6_direct_pick",
        r"E:\gua\czn\tw-data\fixtures\s6\s6_direct_pick.png",
    );
    assert_eq!(rec.frame.page_id, PageId::S6Overlay.raw());
    assert_eq!(rec.frame.subtype, Some(5));
    assert!(obs.season.s6.direct_pick, "direct_pick should be true");

    // 18. S6 2-row 10-item loot notice ("獲得道具") gets distinct noticeKey hashed over the loot grid
    let (rec, _) = run(
        "s6_loot_10items",
        r"E:\gua\czn\tw-data\fixtures\s6\s6_loot_10items.png",
    );
    assert_eq!(rec.frame.page_id, PageId::Notice.raw());
    let notice_key = rec
        .frame
        .markers
        .get("noticeKey")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        notice_key.starts_with("notice:获得道具提示::"),
        "expected distinct loot noticeKey, got {notice_key:?}"
    );

    // 19. S6 SeasonList Difficulty VIII with PT minimum + affix exclusions enabled:
    // verifies TW storage_pt (160pt), plain-text S6 modifiers (4 affixes, 0 unread, bottom_clear),
    // and TW 再次觀測 purple refresh button readiness.
    let mut s6_filter_cfg = round_cfg.clone();
    s6_filter_cfg.codex.season_minimum_pt = 170;
    s6_filter_cfg.codex.season_exclusions = AffixExclusions::new([(AffixFamily::Careless, 1)]);
    let diff8_frame = load_frame_1280x720(r"E:\gua\czn\tw-data\fixtures\s6\s6_diff8.png");
    let mut diff8_session = Session::default();
    let diff8_rec = recognizer.read_live(&diff8_frame, &mut diff8_session, &vision, &ocr);
    let diff8_obs = recognizer.round_observation(
        &diff8_frame,
        &vision,
        &diff8_rec,
        RoundVisionContext {
            config: &s6_filter_cfg,
            goals: &goals,
            generation: 1,
            ocr: Some(&ocr),
            skip_confirmation_ocr: false,
            expects_free_equipment: false,
        },
    );
    println!(
        "[s6_diff8] page={} pt={:?} refresh={:?} affixes={:?}",
        diff8_rec.frame.page_id,
        diff8_obs.codex.season_pt,
        diff8_obs.codex.season_refresh_ready,
        diff8_obs.codex.season_affixes,
    );
    assert_eq!(diff8_rec.frame.page_id, PageId::SeasonList.raw());
    assert_eq!(diff8_obs.codex.season_pt, Some(160));
    assert_eq!(diff8_obs.codex.season_refresh_ready, Some(true));
    let affixes = diff8_obs
        .codex
        .season_affixes
        .as_ref()
        .expect("S6 plain-text season affixes should be parsed");
    assert!(affixes.bottom_clear, "bottom_clear should be true");
    assert_eq!(affixes.unread_rows, 0, "expected 0 unread affix rows");
    for expected in [
        VisibleAffix {
            family: AffixFamily::Tyrant,
            tier: 4,
        },
        VisibleAffix {
            family: AffixFamily::Decay,
            tier: 1,
        },
        VisibleAffix {
            family: AffixFamily::Careless,
            tier: 1,
        },
        VisibleAffix {
            family: AffixFamily::Revenge,
            tier: 2,
        },
    ] {
        assert!(
            affixes.visible.contains(&expected),
            "missing expected affix {expected:?} in {:?}",
            affixes.visible
        );
    }
}
