//! Synthetic button geometry exercises the whole OCR-box → core boundary. A
//! private, opt-in directory adds historical home frames without embedding them.
use std::{cell::Cell, path::PathBuf};
use sugar_core::{
    ActionTag, FrameSnapshot, InputCommand, PageId, PageVisit, PauseReason, RuleContext,
    RuleDecision,
    sortie::{SortieConfig, SortieEvidence, SortiePanel, SortieState},
};
use sugar_vision::{
    Crop, FRAME_BYTES, OcrLine, OcrProvider, OcrResult, OcrSite, RgbaFrame, Rotation,
    sortie_evidence::read,
};

struct Labels {
    data: Vec<OcrLine>,
    calls: Cell<u32>,
}

impl OcrProvider for Labels {
    fn recognize(&self, site: OcrSite, crop: Crop<'_>) -> Option<OcrResult> {
        self.calls.set(self.calls.get() + 1);
        assert_eq!(site, OcrSite::EntryList);
        assert_eq!((crop.width(), crop.height()), (1280, 720));
        Some(OcrResult::Text(self.data.clone()))
    }
}

fn config() -> SortieConfig {
    SortieConfig {
        enabled: true,
        accept_entry_cost: true,
        difficulty: Some(65),
        round_limit: 1,
    }
}

fn labels(lines: &[&str], boxes: &[(&str, u16, u16, bool)]) -> (RgbaFrame, Labels) {
    let mut bytes = vec![0; FRAME_BYTES];
    let mut data: Vec<_> = lines
        .iter()
        .map(|text| OcrLine {
            text: (*text).into(),
            rect: None,
        })
        .collect();
    for &(text, x, y, active) in boxes {
        let (x, y) = (x as usize, y as usize);
        for row in y - 14..y + 14 {
            for col in x - 50..x + 50 {
                let offset = (row * 1280 + col) * 4;
                let rgb = if col % 6 < 2 {
                    [244, 246, 250]
                } else if active {
                    [227, 116, 34]
                } else {
                    [83, 86, 90]
                };
                bytes[offset..offset + 3].copy_from_slice(&rgb);
            }
        }
        data.push(OcrLine {
            text: text.into(),
            rect: Some([
                (x - 50) as f64,
                (y - 14) as f64,
                (x + 50) as f64,
                (y + 14) as f64,
            ]),
        });
    }
    (
        RgbaFrame::new(bytes).unwrap(),
        Labels {
            data,
            calls: Cell::new(0),
        },
    )
}

fn replay(page: PageId, lines: &[&str], boxes: &[(&str, u16, u16, bool)]) -> SortieEvidence {
    let (frame, provider) = labels(lines, boxes);
    read(
        frame.view(Rotation::Normal, None),
        page,
        Some(&provider),
        config(),
    )
}

fn decide(view: SortieEvidence) -> RuleDecision {
    let mut state = SortieState::default();
    let mut ctx = RuleContext {
        now_ms: 100,
        visit: PageVisit(1),
        has_suspended: false,
        frame: view.normalize(FrameSnapshot::unknown(1, None)),
    };
    let _ = state.decide(&ctx, config(), &view);
    ctx.frame.sequence = 2;
    ctx.now_ms = 380;
    state
        .decide(&ctx, config(), &view)
        .expect("sortie decision")
}

#[test]
fn difficulty_is_label_driven_and_does_not_use_an_index_or_any_costed_action() {
    let cases = [
        (
            PageId::Unknown,
            &["出击", "难度选择"][..],
            vec![("LV.80", 300, 300, true), ("ＬＶ．６５", 677, 326, false)],
            ActionTag::SortieDifficulty,
            [677, 326],
        ),
        (
            PageId::Unknown,
            &["出击记录", "次元奇点", "LV.65"],
            vec![("出击准备", 973, 611, true)],
            ActionTag::SortieOpen,
            [973, 611],
        ),
        (
            PageId::Formation,
            &["出击", "危险变数", "硬核", "LV.65"],
            vec![("进入", 1013, 643, true), ("10以太", 1190, 643, true)],
            ActionTag::SortieStart,
            [1013, 643],
        ),
        (
            PageId::Formation,
            &["出击", "可获得战利品", "无法获取存储数据", "LV.65"],
            vec![("进入10以太", 1013, 643, true)],
            ActionTag::SortieStart,
            [1013, 643],
        ),
        (
            PageId::ExplorationResult,
            &["探险结果", "完成"],
            vec![("出击记录", 453, 631, false), ("确认", 870, 632, true)],
            ActionTag::SortieContinue,
            [870, 632],
        ),
        (
            PageId::Confirmation,
            &["出击：LV.65", "是否以该难度进入？"],
            vec![("模拟出击", 388, 361, true), ("出击", 800, 361, true)],
            ActionTag::SortieStart,
            [388, 361],
        ),
        (
            PageId::NetworkDialog,
            &[
                "出击：LV.65",
                "此前进行的出击信息仍然保留着。",
                "是否继续？",
            ],
            vec![("确认", 731, 551, true)],
            ActionTag::SortieContinue,
            [731, 551],
        ),
        (
            PageId::ExplorationResult,
            &["探险结果", "出击记录", "完成"],
            vec![("下一步", 905, 667, true)],
            ActionTag::SortieContinue,
            [905, 667],
        ),
    ];
    for (page, labels, buttons, tag, point) in cases {
        let evidence = replay(page, labels, &buttons);
        let RuleDecision::Offer(spec) = decide(evidence) else {
            panic!("{evidence:?}")
        };
        assert_eq!(spec.tag(), tag);
        assert_eq!(spec.input_command(), &InputCommand::Tap(point.into()));
    }
}

#[test]
fn command_menu_chooses_the_solo_label_only_and_never_the_coop_card() {
    let menu = replay(
        PageId::Unknown,
        &["作战指挥"],
        &[("出击", 423, 532, false), ("联合作战", 870, 530, false)],
    );
    assert_eq!(menu.panel, SortiePanel::Command);
    assert_eq!(menu.button, Some([423, 532].into()));
    let home = replay(
        PageId::Unknown,
        &[],
        &[
            ("作战指挥", 1136, 190, false),
            ("模拟", 1152, 252, false),
            ("卡厄思", 1145, 314, false),
        ],
    );
    assert_eq!(home.panel, SortiePanel::Home);
    assert_eq!(home.button, Some([1136, 190].into()));
    for labels in [
        vec![("联合作战", 870, 530, false)],
        vec![("出击", 813, 530, false), ("联合作战", 392, 530, false)],
        vec![("出击", 398, 430, false), ("联合作战", 870, 530, false)],
    ] {
        assert_eq!(replay(PageId::Unknown, &["作战指挥"], &labels).button, None);
    }
}

#[test]
fn only_an_unambiguous_price_next_to_the_team_enter_button_can_be_offered() {
    for (price, y) in [
        ("10", 632),
        ("10以太", 420),
        ("30以太", 632),
        ("30", 632),
        ("30以太", 420),
        ("60以太", 632),
        ("30理性", 632),
        ("以太不足", 632),
        ("30水晶", 632),
    ] {
        let view = replay(
            PageId::Formation,
            &["出击", "危险变数", "LV.65"],
            &[("进入", 921, 632, true), (price, 1159, y, true)],
        );
        assert_eq!(view.entry_cost, None, "{price}");
        assert!(!matches!(decide(view), RuleDecision::Offer(_)));
    }
}

#[test]
fn carousel_requires_level_and_both_arrow_wings_and_wont_press_the_lock() {
    let check = |level: &str, right: bool, complete: bool, locked: bool| {
        let (frame, provider) = labels(
            &["出击", "战术优化", "出击记录", "危险变量"],
            &[(level, 635, 333, false), ("进入", 635, 659, true)],
        );
        let mut pixels = frame.bytes().to_vec();
        let mut white = |x: i32, y: i32| {
            let at = ((1280 * y + x) * 4) as usize;
            pixels[at..at + 3].fill(244);
        };
        let (tip, dir) = if right { (902, -1) } else { (373, 1) };
        for dy in -35i32..=35 {
            if complete || dy < 0 {
                white(tip + dir * dy.abs(), 363 + dy);
                if dy.abs() <= 13 {
                    white(tip + dir * 38, 363 + dy);
                }
            }
        }
        if locked {
            for y in 657..669 {
                for x in 790..800 {
                    white(x, y);
                }
            }
        }
        read(
            RgbaFrame::new(pixels).unwrap().view(Rotation::Normal, None),
            PageId::Unknown,
            Some(&provider),
            config(),
        )
    };
    for (name, right) in [("LV.50", true), ("LV.80", false)] {
        let valid = check(name, right, true, false);
        assert_eq!(valid.panel, SortiePanel::Lobby);
        assert_eq!(valid.button, None);
        let RuleDecision::Offer(spec) = decide(valid) else {
            panic!("{valid:?}");
        };
        assert_eq!(spec.tag(), ActionTag::SortieDifficulty);
        let InputCommand::Tap(point) = spec.input_command() else {
            panic!("expected an arrow tap");
        };
        assert!(point.0[0].abs_diff(if right { 884 } else { 391 }) <= 2);
        assert!(point.0[1].abs_diff(363) <= 2);
        for invalid in [
            check(name, !right, true, false),
            check(name, right, false, false),
        ] {
            assert_eq!(invalid.level_button, None);
            assert_eq!(decide(invalid), RuleDecision::Idle);
        }
    }
    let unlocked = check("LV.65", true, true, false);
    assert_eq!(unlocked.panel, SortiePanel::Lobby);
    assert_eq!(unlocked.button, Some([635, 659].into()));
    assert_eq!(check("LV.65", true, true, true).button, None);
    assert_eq!(check("LV.?", true, true, false).button, None);
}

#[test]
fn generic_confirm_or_unread_result_does_not_count_or_leave() {
    for lines in [
        vec!["探险结果", "完成"],
        vec!["探险结果"],
        vec!["探险结果", "完成", "失败"],
    ] {
        let evidence = replay(
            PageId::ExplorationResult,
            &lines,
            &[("出击记录", 430, 635, false), ("确认", 828, 390, true)],
        );
        assert_eq!(evidence.button, None);
        assert_eq!(decide(evidence), RuleDecision::Idle);
    }
}

#[test]
fn blocked_recharge_and_join_screens_never_take_the_underlying_go_button() {
    for phrases in [
        vec!["出击：LV.65", "是否以该难度进入？"],
        vec!["理性不足。", "是否消耗30以太继续？"],
        vec!["出击记录", "LV.65", "是否额外消耗1个资源进行出击？"],
        vec!["请选择第二个会合的主战员。"],
        vec!["出击", "危险变数", "硬核模式说明"],
    ] {
        let evidence = replay(
            PageId::Unknown,
            &phrases,
            &[("出击", 980, 622, true), ("确认", 820, 380, true)],
        );
        assert_eq!(
            decide(evidence),
            RuleDecision::Hold(PauseReason::BattleTakeover)
        );
    }
}

#[test]
fn title_alone_disabled_duplicate_and_unlocated_boxes_cannot_launch() {
    assert_eq!(
        replay(PageId::Unknown, &["出击"], &[]).panel,
        SortiePanel::Absent
    );
    let labels = &["出击记录", "LV.65"];
    for view in [
        replay(PageId::Unknown, labels, &[("出击准备", 900, 452, false)]),
        replay(
            PageId::Unknown,
            labels,
            &[("出击准备", 900, 452, true), ("出击准备", 480, 480, true)],
        ),
        replay(PageId::Unknown, &["出击记录", "出击准备", "LV.65"], &[]),
        replay(
            PageId::Unknown,
            &["出击记录", "出击准备", "LV.65"],
            &[("出击准备", 790, 600, true)],
        ),
    ] {
        assert_eq!(view.panel, SortiePanel::Lobby);
        assert!(view.button.is_none());
        assert_eq!(decide(view), RuleDecision::Idle);
    }
    let unrelated = replay(
        PageId::ExplorationResult,
        &["探险结果", "完成"],
        &[("下一步", 860, 625, true)],
    );
    assert_eq!(unrelated.panel, SortiePanel::Absent);
    let cancellation = replay(
        PageId::Confirmation,
        &["出击准备", "出击记录"],
        &[("确认", 780, 412, true)],
    );
    assert_eq!(cancellation.panel, SortiePanel::Absent);
}

#[test]
fn legacy_character_screen_text_can_only_block_never_start_a_sortie() {
    for page in [PageId::CharacterFlash, PageId::CharacterCopy] {
        assert_eq!(
            replay(
                page,
                &["出击记录", "LV.65"],
                &[("出击准备", 890, 531, true)]
            )
            .panel,
            SortiePanel::Absent
        );
        let blocked = replay(
            page,
            &["理性不足", "是否消耗30以太继续？"],
            &[("确认", 831, 563, true)],
        );
        assert_eq!(blocked.panel, SortiePanel::Payment);
        assert_eq!(
            blocked.normalize(FrameSnapshot::known(1, page)).page,
            PageId::Sortie
        );
        assert_eq!(blocked.button, None);
    }
}

#[test]
fn shared_battle_and_farming_do_not_pay_for_sortie_ocr() {
    let (image, ocr) = labels(
        &["出击", "战术优化", "LV.65"],
        &[("出击准备", 912, 614, true)],
    );
    for page in [
        PageId::Battle,
        PageId::Route,
        PageId::Shop,
        PageId::Dice,
        PageId::Event,
        PageId::Notice,
    ] {
        assert_eq!(
            read(
                image.view(Rotation::Normal, None),
                page,
                Some(&ocr),
                config()
            ),
            SortieEvidence::default()
        );
    }
    assert_eq!(
        read(
            image.view(Rotation::Normal, None),
            PageId::Unknown,
            Some(&ocr),
            SortieConfig::default()
        ),
        SortieEvidence::default()
    );
    assert_eq!(ocr.calls.get(), 0);
}

#[test]
#[ignore = "requires mainland home captures in SUGAR_SORTIE_HOME_FIXTURES"]
fn historical_home_frames_if_supplied_use_the_verified_shortcut_in_both_orientations() {
    let root =
        std::env::var_os("SUGAR_SORTIE_HOME_FIXTURES").expect("set SUGAR_SORTIE_HOME_FIXTURES");
    let mut n = 0;
    for path in std::fs::read_dir(PathBuf::from(root)).unwrap() {
        let path = path.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "png") {
            continue;
        }
        let frame = RgbaFrame::new(image::open(&path).unwrap().into_rgba8().into_raw()).unwrap();
        let ocr = Labels {
            data: Vec::new(),
            calls: Cell::new(0),
        };
        for (image, rotation) in [
            (&frame, Rotation::Normal),
            (&frame.reversed(), Rotation::Reversed),
        ] {
            let evidence = read(
                image.view(rotation, None),
                PageId::Home,
                Some(&ocr),
                config(),
            );
            assert_eq!(evidence.button, Some([1150, 192].into()), "{path:?}");
            assert_eq!(evidence.panel, SortiePanel::Home);
            assert_eq!(ocr.calls.get(), 0);
            n += 1;
        }
    }
    assert!(n > 0, "empty home fixture folder");
    eprintln!("verified {n} home frames (both orientations)");
}

#[test]
fn tw_formation_icon_price_empty_slot_choose_member_resume_and_summary() {
    // Active TW Formation with violet pill + Aether canister icon + "10" + "建議 LV.60" excluded.
    let (frame, mut provider) = labels(
        &["出擊", "危險變數", "可獲得戰利品", "無法獲得存檔資料"],
        &[
            ("Lv.65", 905, 138, false),
            ("建議", 904, 184, false),
            ("LV.60", 1215, 184, false),
            ("進入", 921, 656, false),
            ("10", 1216, 659, false),
        ],
    );
    let mut pixels = frame.bytes().to_vec();
    // Paint violet pill to the right of "進入" (x=966..=1131, y=642..=670).
    for y in 642..=670 {
        for x in 966..=1131 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[138, 102, 198]);
        }
    }
    // Paint cyan + violet Aether canister icon left of "10" (x=1148..=1200, y=641..=677).
    for y in 648..=668 {
        for x in 1158..=1168 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[120, 210, 235]);
        }
        for x in 1172..=1182 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[170, 110, 225]);
        }
    }
    let formation = read(
        RgbaFrame::new(pixels).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&provider),
        config(),
    );
    assert_eq!(formation.panel, SortiePanel::Formation);
    assert_eq!(formation.level, Some(65));
    assert_eq!(formation.entry_cost, Some(10));
    assert_eq!(formation.button, Some([921, 656].into()));

    // Empty TW Formation (gray "進入" omitted by OCR, "戰鬥員配置" present) yields Formation with button=None.
    provider.data.retain(|line| line.text != "進入");
    provider.data.push(OcrLine {
        text: "戰鬥員配置".into(),
        rect: Some([102.0, 16.5, 238.0, 51.0]),
    });
    let empty_formation = read(
        frame.view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&provider),
        config(),
    );
    assert_eq!(empty_formation.panel, SortiePanel::Formation);
    assert_eq!(empty_formation.level, Some(65));
    assert_eq!(empty_formation.button, None);

    // TW ChooseMember phrases (including recruit beacons and warning popups) always pause.
    for phrases in [
        vec!["請選擇第2位加入的戰鬥員。"],
        vec!["發送會合訊號", "隨機戰鬥員中1名加入"],
        vec!["隊伍人數不足，可能難以順利出擊"],
    ] {
        let view = replay(PageId::Unknown, &phrases, &[("進入", 921, 656, true)]);
        assert_eq!(view.panel, SortiePanel::ChooseMember, "{phrases:?}");
        assert_eq!(decide(view), RuleDecision::Hold(PauseReason::BattleTakeover));
    }

    // TW Resume ("有進行中的出擊資訊" + "是否要繼續進行" + "繼續進行").
    let resume = replay(
        PageId::NetworkDialog,
        &["出擊：LV.65", "有進行中的出擊資訊。", "是否要繼續進行？"],
        &[("繼續進行", 823, 552, true)],
    );
    assert_eq!(resume.panel, SortiePanel::Resume);
    assert_eq!(resume.level, Some(65));
    assert_eq!(resume.button, Some([823, 552].into()));

    // TW 3-page ending: run record Summary -> Won (探索結果/完成/下一步) -> reward Summary (獎勵/確認).
    let run_summary = replay(
        PageId::Unknown,
        &["危險變數", "所需時間", "完成時間", "分數", "外圍"],
        &[("確認", 1188, 664, true)],
    );
    assert_eq!(run_summary.panel, SortiePanel::Summary);
    assert_eq!(run_summary.button, Some([1188, 664].into()));

    let won = replay(
        PageId::Unknown,
        &["探索結果", "完成"],
        &[("出擊紀錄", 912, 660, false), ("下一步", 1183, 661, true)],
    );
    assert_eq!(won.panel, SortiePanel::Won);
    assert_eq!(won.button, Some([1183, 661].into()));

    let reward_summary = replay(
        PageId::ExplorationResult,
        &["LV.60", "獎勵"],
        &[("出擊紀錄", 912, 660, false), ("確認", 1193, 661, true)],
    );
    assert_eq!(reward_summary.panel, SortiePanel::Summary);
    assert_eq!(reward_summary.button, Some([1193, 661].into()));
}

struct MultiSiteOcr {
    full: Vec<OcrLine>,
    pill: Vec<OcrLine>,
}

impl OcrProvider for MultiSiteOcr {
    fn recognize(&self, site: OcrSite, _: Crop<'_>) -> Option<OcrResult> {
        match site {
            OcrSite::EntryList => Some(OcrResult::Text(self.full.clone())),
            OcrSite::SortieEnterButton => Some(OcrResult::Text(self.pill.clone())),
            _ => None,
        }
    }
}

#[test]
fn tw_lv80_variables_and_magenta_formation_pill_fallback() {
    // 1. Lv.80 危險變數 / 變數列表 screen yields Variables with bottom-right dark-violet 進入.
    let (frame, provider) = labels(
        &["危險變數", "變數列表", "第0階段/30"],
        &[("進入", 1196, 658, false)],
    );
    let mut pixels = frame.bytes().to_vec();
    for y in 644..=672 {
        for x in 976..=1151 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[95, 69, 112]);
        }
    }
    let vars = read(
        RgbaFrame::new(pixels).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&provider),
        SortieConfig {
            difficulty: Some(80),
            ..config()
        },
    );
    assert_eq!(vars.panel, SortiePanel::Variables);
    assert_eq!(vars.button, Some([1196, 658].into()));
    let RuleDecision::Offer(spec) = decide(vars) else {
        panic!("Variables must offer SortieOpen: {vars:?}");
    };
    assert_eq!(spec.tag(), ActionTag::SortieOpen);
    assert_eq!(spec.input_command(), &InputCommand::Tap([1196, 658].into()));

    // 2. Lv.80 magenta Formation where full-screen OCR drops "進入" recovers via SortieEnterButton.
    let (frame, full_provider) = labels(
        &[
            "戰鬥員配置",
            "出擊",
            "危險變數",
            "可獲得戰利品",
            "無法獲得存檔資料",
        ],
        &[
            ("Lv.80", 905, 138, false),
            ("建議", 904, 184, false),
            ("LV.60", 1215, 184, false),
            ("10", 1216, 660, false),
        ],
    );
    let mut pixels = frame.bytes().to_vec();
    for y in 640..=678 {
        for x in 885..=1240 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[165, 45, 138]);
        }
    }
    // Paint white glyph strokes inside the "進入" box (895..=949, 643..=675) so control() passes.
    for y in 648..=668 {
        for x in 902..=942 {
            if (x + y) % 3 == 0 {
                let at = (y * 1280 + x) * 4;
                pixels[at..at + 3].copy_from_slice(&[245, 245, 245]);
            }
        }
    }
    // Paint cyan + violet Aether canister icon left of "10" (x=1148..=1200, y=642..=678).
    for y in 648..=668 {
        for x in 1158..=1168 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[120, 210, 235]);
        }
        for x in 1172..=1182 {
            let at = (y * 1280 + x) * 4;
            pixels[at..at + 3].copy_from_slice(&[170, 110, 225]);
        }
    }
    let multi = MultiSiteOcr {
        full: full_provider.data.clone(),
        pill: vec![
            OcrLine {
                text: "進入".into(),
                rect: Some([50.0, 23.5, 104.0, 55.0]),
            },
            OcrLine {
                text: "10".into(),
                rect: Some([356.5, 27.5, 384.0, 51.0]),
            },
        ],
    };
    let rgba = RgbaFrame::new(pixels).unwrap();
    let cfg80 = SortieConfig {
        difficulty: Some(80),
        ..config()
    };
    let form = read(rgba.view(Rotation::Normal, None), PageId::Unknown, Some(&multi), cfg80);
    assert_eq!(form.panel, SortiePanel::Formation);
    assert_eq!(form.level, Some(80));
    assert_eq!(form.entry_cost, Some(10));
    assert!(form.button.is_some());

    // 3. Payment blocker detected on the pill fallback immediately turns into Payment.
    let blocked = MultiSiteOcr {
        full: full_provider.data,
        pill: vec![
            OcrLine {
                text: "進入".into(),
                rect: Some([50.0, 23.5, 104.0, 55.0]),
            },
            OcrLine {
                text: "30以太".into(),
                rect: Some([320.0, 27.5, 390.0, 51.0]),
            },
        ],
    };
    let paid = read(rgba.view(Rotation::Normal, None), PageId::Unknown, Some(&blocked), cfg80);
    assert_eq!(paid.panel, SortiePanel::Payment);
    assert_eq!(paid.button, None);
    assert_eq!(paid.entry_cost, None);

    // 4. Extreme Mode launch confirmation modal & Lv.80 failure result/reward screens without 出擊紀錄.
    let (ext_frame, ext_provider) = labels(
        &["極限模式", "致命攻擊", "高危怪物激增", "週內不再顯示"],
        &[("確認", 1199, 660, false)],
    );
    let mut ext_px = ext_frame.bytes().to_vec();
    for y in 646..=674 {
        for x in 979..=1154 {
            let at = (y * 1280 + x) * 4;
            ext_px[at..at + 3].copy_from_slice(&[138, 102, 198]);
        }
    }
    let ext = read(
        RgbaFrame::new(ext_px).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&ext_provider),
        cfg80,
    );
    assert_eq!(ext.panel, SortiePanel::ExtremeConfirm);
    assert_eq!(ext.button, Some([1199, 660].into()));

    let (fail_frame, fail_provider) = labels(
        &["探索結果", "失敗", "最終分數", "難度及懲罰加成", "戰鬥失敗"],
        &[("下一步", 1182, 661, false)],
    );
    let mut fail_px = fail_frame.bytes().to_vec();
    for y in 647..=675 {
        for x in 962..=1137 {
            let at = (y * 1280 + x) * 4;
            fail_px[at..at + 3].copy_from_slice(&[138, 102, 198]);
        }
    }
    let fail = read(
        RgbaFrame::new(fail_px).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&fail_provider),
        cfg80,
    );
    assert_eq!(fail.panel, SortiePanel::Lost);
    assert_eq!(fail.button, Some([1182, 661].into()));

    let (rew_frame, rew_provider) = labels(
        &["LV.60", "未知", "無法測定", "Lv.80", "戰鬥失敗"],
        &[("確認", 1192, 661, false)],
    );
    let mut rew_px = rew_frame.bytes().to_vec();
    for y in 647..=675 {
        for x in 972..=1147 {
            let at = (y * 1280 + x) * 4;
            rew_px[at..at + 3].copy_from_slice(&[138, 102, 198]);
        }
    }
    let rew = read(
        RgbaFrame::new(rew_px).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&rew_provider),
        cfg80,
    );
    assert_eq!(rew.panel, SortiePanel::Summary);
    assert_eq!(rew.button, Some([1192, 661].into()));

    // 5. Lv.80 failure/retreat 4th page: TIP growth screen with violet 下一步 pill.
    let (tip_frame, tip_provider) = labels(
        &[
            "TIP",
            "Lv.80",
            "敵人資訊",
            "詳細資訊",
            "可以透過以下方法讓幹員獲得更進一步的成長。",
            "戰鬥員潛力",
        ],
        &[("下一步", 1182, 661, false)],
    );
    let mut tip_px = tip_frame.bytes().to_vec();
    for y in 647..=675 {
        for x in 962..=1137 {
            let at = (y * 1280 + x) * 4;
            tip_px[at..at + 3].copy_from_slice(&[138, 102, 198]);
        }
    }
    let tip = read(
        RgbaFrame::new(tip_px).unwrap().view(Rotation::Normal, None),
        PageId::PowerNotice,
        Some(&tip_provider),
        cfg80,
    );
    assert_eq!(tip.panel, SortiePanel::Tip);
    assert_eq!(tip.button, Some([1182, 661].into()));
    let tip_frame = tip.normalize(sugar_core::FrameSnapshot::known(1, PageId::PowerNotice));
    assert_eq!(tip_frame.page, PageId::Sortie);
    assert_eq!(tip_frame.subtype, Some(SortiePanel::Tip as u16));

    // 6. Mid-run Outer Boss Settlement screen lists an optional rationality loot row
    // ("額外戰利品" + "消耗1個理性兌換獎勵") alongside "繼續進行" and must stay Absent.
    let mid_boss_settlement = replay(
        PageId::Settlement,
        &[
            "結算",
            "戰利品",
            "額外戰利品",
            "消耗1個理性兌換獎勵",
            "暫時返回",
            "繼續進行",
        ],
        &[("獲得", 1074, 278, false)],
    );
    assert_eq!(mid_boss_settlement.panel, SortiePanel::Absent);

    // 7. Full-squad run Summary screen skips full-screen 1280x720 OCR via
    // targeted header + confirm crops when `[Share] [確認]` is visible.
    struct FastSummaryOcr;
    impl OcrProvider for FastSummaryOcr {
        fn recognize(&self, site: OcrSite, crop: Crop<'_>) -> Option<OcrResult> {
            match (site, crop.width(), crop.height()) {
                (OcrSite::EntryList, 660, 235) => Some(OcrResult::Text(vec![
                    OcrLine { text: "Lv.80".into(), rect: None },
                    OcrLine { text: "危險變數".into(), rect: None },
                    OcrLine { text: "所需時間".into(), rect: None },
                    OcrLine { text: "完成時間".into(), rect: None },
                    OcrLine { text: "分數".into(), rect: None },
                    OcrLine { text: "外圍".into(), rect: None },
                ])),
                (OcrSite::SortieEnterButton, 280, 90) => Some(OcrResult::Text(vec![OcrLine {
                    text: "確認".into(),
                    // Crop-local rect around (195, 41) -> screen (1185, 666)
                    rect: Some([145.0, 27.0, 245.0, 55.0]),
                }])),
                other => panic!("unexpected full-screen or unknown OCR crop: {other:?}"),
            }
        }
    }
    let mut sum_px = vec![0; FRAME_BYTES];
    // Violet confirm pill at bottom-right (x=965..1245, y=645..688)
    for y in 645..=688 {
        for x in 965..=1245 {
            let at = (y * 1280 + x) * 4;
            let rgb = if x >= 1135 && x <= 1235 && x % 5 < 2 && y >= 652 && y <= 680 {
                [245, 245, 250]
            } else {
                [168, 105, 218]
            };
            sum_px[at..at + 3].copy_from_slice(&rgb);
        }
    }
    // White share icon strokes inside x=934..970, y=646..682 (~250 bright pixels)
    for y in 652..=676 {
        for x in 942..=962 {
            if (x - 942) % 2 == 0 {
                let at = (y * 1280 + x) * 4;
                sum_px[at..at + 3].copy_from_slice(&[235, 235, 240]);
            }
        }
    }
    let fast_sum = read(
        RgbaFrame::new(sum_px).unwrap().view(Rotation::Normal, None),
        PageId::Unknown,
        Some(&FastSummaryOcr),
        cfg80,
    );
    assert_eq!(fast_sum.panel, SortiePanel::Summary);
    assert_eq!(fast_sum.button, Some([1185, 666].into()));
}
