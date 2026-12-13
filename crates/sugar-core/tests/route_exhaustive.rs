//! The oracle enumerates complete journeys and sums player inputs. It does not
//! call either route solver, interpret their explanations, or reuse their scores.
use sugar_core::{
    ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, FrameSnapshot, GoalActor,
    GoalConfig, GoalLedger, GoalSection, InputCommand, PageId,
    round::{Round, RoundConfig, RoundObservation},
    route_map::{MapEvidence, MapTile, NodePosition, RouteNode, RoutePick, RouteWeights},
    route_survey::{MapView, SurveyPoint},
    season_s3::{S3RouteStyle, S3Stage},
    seasons::Season,
};

const START: SurveyPoint = (0, 3);

// Rows 2, 3 and 4. The top row starts with a battle but can reach two shops.
// The bottom row can reach two safe zones. The middle row can reach three events.
fn board() -> MapView {
    use RouteNode::*;
    let tile = |kind| {
        Some(MapTile {
            kind,
            reward: Default::default(),
        })
    };
    let column = |a, b, c| [None, tile(a), tile(b), tile(c), None];
    MapView {
        start: Some(START),
        columns: vec![
            [None, None, tile(Empty), None, None],
            column(Battle, Event, Safety),
            column(Shop, Event, Safety),
            column(Shop, Event, Elite),
        ],
        links: [
            (START, [(1, 2), (1, 3), (1, 4)].into()),
            ((1, 2), [(2, 2)].into()),
            ((1, 3), [(2, 3), (2, 4)].into()),
            ((1, 4), [(2, 4)].into()),
            ((2, 2), [(3, 2)].into()),
            ((2, 3), [(3, 2), (3, 3)].into()),
            ((2, 4), [(3, 3), (3, 4)].into()),
        ]
        .into(),
        boss_from: [(3, 2), (3, 3), (3, 4)].into(),
    }
}

fn enumerate(map: &MapView, weights: [u8; 8]) -> (u16, [SurveyPoint; 3]) {
    let mut paths = Vec::new();
    for &a in &map.links[&START] {
        for &b in &map.links[&a] {
            for &c in &map.links[&b] {
                if map.boss_from.contains(&c) {
                    let path = [a, b, c];
                    let score = path
                        .iter()
                        .map(|&point| {
                            let kind = map.tile(point).unwrap().kind;
                            u16::from(weights[kind as usize - 1])
                        })
                        .sum::<u16>();
                    paths.push((score, path));
                }
            }
        }
    }
    assert_eq!(paths.len(), 7);
    // Ties use the first visible choice at each fork.
    paths
        .into_iter()
        .min_by_key(|&(score, path)| (std::cmp::Reverse(score), path))
        .unwrap()
}

#[test]
fn every_combination_of_zero_medium_and_high_weights_matches_exhaustive_search() {
    let map = board();
    for mut id in 0..3u32.pow(5) {
        let mut weights = [0; 8];
        for value in &mut weights[..5] {
            *value = [0, 37, 100][(id % 3) as usize];
            id /= 3;
        }
        let (score, route) = enumerate(&map, weights);
        let plan = map
            .plan(START, RouteWeights(weights.map(f64::from)), None, false)
            .unwrap();
        assert_eq!(plan.score, f64::from(score), "{weights:?}");
        assert!(
            plan.steps.iter().map(|step| step.point).eq(route),
            "{weights:?}: {plan:?}, expected {route:?}"
        );
    }
}

#[test]
fn f06_distant_badges_use_the_configured_special_node_weight() {
    for (base, reward, s3) in [
        (RouteNode::Battle, RouteNode::BattleReward, true),
        (RouteNode::Elite, RouteNode::EliteReward, true),
        (RouteNode::Event, RouteNode::EventReward, false),
    ] {
        let mut map = board();
        let destination = map.columns[3][3].as_mut().unwrap();
        destination.kind = base;
        destination.reward.mask_body = s3;
        destination.reward.desire = !s3;
        let mut weights = [1.; 8];
        weights[reward as usize - 1] = 90.;
        let plan = map.plan(START, RouteWeights(weights), None, false).unwrap();
        assert_eq!(plan.score, 92., "{base:?}");
        assert_eq!(plan.steps.last().unwrap().point, (3, 4));
    }
}

#[test]
fn selected_weight_profile_drives_the_route_chart_and_physical_first_button() {
    let shop = [0, 0, 10, 5, 100, 0, 0, 0];
    let event = [0, 0, 100, 5, 10, 0, 0, 0];
    let avoid = [0, 0, 20, 100, 5, 0, 0, 0];
    let mixed = [0, 0, 70, 45, 90, 0, 0, 0];
    for (element, general, seasonal, stage, expected) in [
        (None, shop, None, None, shop),
        (None, [25; 8], None, None, [25; 8]),
        (Some(1), mixed, None, None, mixed),
        (Some(4), shop, Some(event), None, event),
        (Some(5), shop, Some(avoid), None, avoid),
        (Some(3), event, Some(avoid), Some(shop), shop),
    ] {
        let mut cfg = RoundConfig::default();
        cfg.routes.map.general_weights = Some(general);
        cfg.routes.map.route_element = element;
        if let Some(n) = element {
            cfg.routes.map.season_weights[usize::from(n - 1)] = seasonal;
            cfg.season.season = Season::from_element(n);
            cfg.season.farming = true;
        }
        if let Some(weights) = stage {
            cfg.season.s3.route_style = S3RouteStyle::Stages;
            cfg.season.s3.stage_weights.insert(S3Stage::Finish, weights);
        }
        let goals = GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: element == Some(3),
            targets: vec![],
            quotas: Default::default(),
        });
        let mut round = Round::new(EngineConfig::default(), cfg, goals, 0);
        let map = board();
        let (_, route) = enumerate(&map, expected);
        let mut compact = MapEvidence::default();
        compact.upper = Some(true);
        let origin = NodePosition::new(3, 1).unwrap();
        compact.set_origin(origin, Some(true));
        for row in 1..=5 {
            let next = NodePosition::new(row, 2).unwrap();
            compact.graph.set_tile(next, map.tile((1, row)));
            compact
                .graph
                .set_link(origin, next, Some(map.links[&START].contains(&(1, row))));
        }
        let mut view = RoundObservation::default();
        view.route.map = Some(compact);
        view.route.survey_enabled = true;
        view.season.s1.preview_control = Some(true);
        view.season.s1.expanded_controls_verified = true;
        let mut page = PageId::Route;
        let mut picked = false;
        for seq in 1..=18 {
            let now = seq * 350;
            view.route.survey_view = (page == PageId::ExpandedMap).then(|| map.clone());
            let step = round.on_frame(now, FrameSnapshot::known(seq, page), &view);
            let EngineStep::Act(intent) = step.engine else {
                continue;
            };
            if intent.action == ActionTag::RouteSelect {
                let pick = [RoutePick::Upper, RoutePick::Middle, RoutePick::Lower]
                    [usize::from(route[0].1 - 2)];
                assert_eq!(
                    intent.input,
                    InputCommand::Tap(pick.point()),
                    "{element:?}, {expected:?}"
                );
                assert_eq!(&*round.route_chart().unwrap().planned, &route);
                picked = true;
                break;
            }
            assert_eq!(intent.action, ActionTag::Navigate);
            round.control(
                now + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
            page = if page == PageId::Route {
                PageId::ExpandedMap
            } else {
                PageId::Route
            };
        }
        assert!(picked, "{element:?}, {expected:?}");
    }
}
