//! Optional local benchmark on real battle frames and the installed CPU / DirectML bundle.
use std::{env, path::PathBuf, time::Instant};
use sugar_core::{
    GoalLedger,
    combat::Strategy,
    round::RoundConfig,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_ocr_onnx::{LocalOcr, ModelConfig, ModelHashes};
use sugar_runner::{LiveObserver, Observer};
use sugar_vision::{Config, OcrProvider, RgbaFrame, Rotation, StubOcr, read_combat_names};
fn dir(name: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}"))
}

fn models() -> ModelConfig {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/portable-ocr-models.json")).unwrap();
    let hash = |key: &str| {
        let hex = manifest[key]["sha256"].as_str().unwrap();
        std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    };
    let config = ModelConfig::from_directory(
        dir("SUGAR_AUDIT_OCR"),
        ModelHashes {
            detector: hash("detector"),
            recognizer: hash("recognizer"),
            dictionary: hash("dictionary"),
            runtime: hash("runtime"),
        },
    );
    if env::var_os("SUGAR_AUDIT_CPU").is_some() {
        config
    } else {
        config.prefer_directml()
    }
}

fn setup() -> (LiveObserver<StubOcr>, RoundConfig, GoalLedger, LocalOcr) {
    let observer = LiveObserver::load(
        dir("SUGAR_BATTLE_ZIP"),
        Config {
            locale: Some("zh-CN".into()),
            ..Default::default()
        },
        StubOcr::default(),
        None,
    )
    .unwrap();
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let mut cfg = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    cfg.round.combat.strategy = Strategy::Suggest;
    observer.prepare(&mut cfg.round);
    let ocr = LocalOcr::load(&models());
    assert_eq!(
        ocr.backend_name(),
        Some(if env::var_os("SUGAR_AUDIT_CPU").is_some() {
            "CPU"
        } else {
            "DirectML + CPU"
        }),
        "{:?}",
        ocr.unavailable_reason()
    );
    (observer, cfg.round, GoalLedger::new(cfg.goals), ocr)
}
fn frame(file: &str) -> RgbaFrame {
    RgbaFrame::new(
        image::open(dir("SUGAR_BATTLE_CORPUS").join(file))
            .unwrap()
            .into_rgba8()
            .into_raw(),
    )
    .unwrap()
}
#[test]
#[ignore = "requires local CN battle captures, runtime data, item catalog and the installed OCR bundle"]
fn exact_hand_titles_and_cached_repeats() {
    // '-' = lowered, covered or truncated. These are strict negatives.
    let cases = [
        (
            "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png",
            "水之伞|水之源|作战分析|泛滥|剑光",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795402569-1d3f8d61/操作后/004738-000435.png",
            "剑华：明|星火燎原|引火|深红领域|观察游戏|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005203-001585.png",
            "剑华：明|星火燎原|焰息相触|斜线斩|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005204-001611.png",
            "剑华：明|星火燎原|斜线斩|剑华：暗",
        ),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000029-001098.png",
            "剑华：明|引火|斩念|入鞘|斩断尘缘|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795406496-552aae82/操作后/004981-006514.png",
            "剑华：明|苍焰吐息|斩念|入鞘|-|深红领域|观察游戏|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795419521-495626ea/操作后/005614-000849.png",
            "剑华：明|星火燎原|苍焰吐息|入鞘|剑刃破晓|观察游戏|恐惧|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795405674-b160c073/操作后/004906-000844.png",
            "-|-|-|引火|-|-|-|-|-|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795393491-8d71126c/操作后/004344-005986.png",
            "-|-|-|-|-|斩念|-|-|剑华：暗",
        ),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000030-001174.png",
            "-|-|-|-|-|斩念|-|-|剑华：暗",
        ),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000053-001843.png",
            "-|-|斩念|-|-|观察游戏|-",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795393491-8d71126c/操作后/004328-004978.png",
            "-|-|斩念|入鞘|-",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795414601-3a1297f6/操作后/005389-002678.png",
            "-|焰息相触|苍焰吐息|斩念|观察游戏|-",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795414601-3a1297f6/操作后/005390-003152.png",
            "剑华：明|星火燎原|-|苍焰吐息|灼灼焰影|-|虚无宣判|剑华：暗",
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795421212-92411743/操作后/005785-005770.png",
            "剑华：明|引火|基尔肯的神眷者|观察游戏|虚无宣判|剑华：暗",
        ),
    ];
    let (mut observer, cfg, goals, ocr) = setup();
    let mut labelled = 0;
    let mut correct = 0;
    let mut excluded = 0;
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    let mut hits = 0;
    for (idx, (file, labels)) in cases.into_iter().enumerate() {
        let capture = frame(file);
        let view = observer
            .observe(&capture, idx as u64 + 1, &cfg, &goals)
            .unwrap()
            .rules
            .common
            .battle
            .combat;
        let pixels = capture.view(Rotation::Normal, None);
        assert_eq!(view.hand_count.unwrap() as usize, labels.split('|').count());
        ocr.clear_cache();
        let start = Instant::now();
        let names = read_combat_names(pixels, &view, &ocr);
        cold.push(start.elapsed().as_micros());
        let first = ocr.cache_stats();
        let start = Instant::now();
        let again = read_combat_names(pixels, &view, &ocr);
        warm.push(start.elapsed().as_micros());
        let second = ocr.cache_stats();
        assert_eq!(names, again);
        assert_eq!(first.misses, second.misses);
        assert!(second.hits > first.hits);
        hits += second.hits - first.hits;
        for (i, label) in labels.split('|').enumerate() {
            if label == "-" {
                excluded += 1;
                assert!(names[i].is_none(), "{file} slot {i}: {:?}", names[i]);
            } else {
                labelled += 1;
                if let Some(name) = &names[i] {
                    assert_eq!(name, label, "{file} slot {i}");
                    correct += 1;
                } else {
                    println!("unread {idx} index {i} {label}");
                    assert!(idx >= 4, "{file} missing {label}");
                }
            }
        }
    }
    cold.sort_unstable();
    warm.sort_unstable();
    println!(
        "{:?} {correct}/{labelled}, {excluded} occluded, {hits} hits, cold / warm P50, P95 (us): {} {} / {} {}",
        ocr.backend_name(),
        cold[7],
        cold[14],
        warm[7],
        warm[14]
    );
    assert!(correct >= 60);
}
