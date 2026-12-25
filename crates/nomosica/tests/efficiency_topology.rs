use nomosica::efficiency::{
    EfficiencyInput, ExecutionTiming, FanoutFacts, GoalAnchorObservation, ReworkFacts,
    TopologyAction, evaluate_efficiency,
};
use nomosica::model::TurnFacts;
use nomosica::protocol::handle_line;
use nomosica::regulator::{BindAnchorRequest, Governor};
use nomosica::store::Store;
use nomosica::synthesizer::HeuristicSynthesizer;

fn input_for(
    previous: [f32; 2],
    current: [f32; 2],
    elapsed_ms: u64,
    fanout: FanoutFacts,
    rework: ReworkFacts,
) -> EfficiencyInput {
    EfficiencyInput {
        anchor: GoalAnchorObservation {
            origin: vec![0.0, 0.0],
            goal: vec![1.0, 0.0],
            previous_state: previous.to_vec(),
            current_state: current.to_vec(),
            deviation_budget: 0.20,
        },
        probe_snr: 0.95,
        execution: ExecutionTiming {
            elapsed_ms,
            budget_ms: 1_000,
        },
        rework,
        fanout,
        thresholds: Default::default(),
    }
}

fn no_rework() -> ReworkFacts {
    ReworkFacts {
        reworked_units: 0,
        total_units: 4,
    }
}

fn normal_fanout() -> FanoutFacts {
    FanoutFacts {
        active_lanes: 1,
        productive_lane_limit: 2,
        coordination_overhead_ratio: 0.05,
    }
}

#[test]
fn converging_run_emits_aggregate_signal_and_positive_rule_gain() {
    let input = input_for([0.20, 0.0], [0.80, 0.02], 300, normal_fanout(), no_rework());
    let first = evaluate_efficiency(&input).unwrap();
    let second = evaluate_efficiency(&input).unwrap();

    assert_eq!(first, second);
    assert_eq!(first.topology.action, TopologyAction::Aggregate);
    assert!(first.topology.intensity > 0.0);
    assert!(first.rule_gain_score > 0.0);
}

#[test]
fn stagnant_run_emits_disperse_signal() {
    let input = input_for(
        [0.40, 0.01],
        [0.40, 0.01],
        900,
        normal_fanout(),
        no_rework(),
    );
    let out = evaluate_efficiency(&input).unwrap();

    assert_eq!(out.topology.action, TopologyAction::Disperse);
    assert!(out.topology.intensity > 0.0);
}

#[test]
fn fanout_overload_emits_join_signal() {
    let input = input_for(
        [0.20, 0.0],
        [0.55, 0.02],
        650,
        FanoutFacts {
            active_lanes: 6,
            productive_lane_limit: 2,
            coordination_overhead_ratio: 0.30,
        },
        no_rework(),
    );
    let out = evaluate_efficiency(&input).unwrap();

    assert_eq!(out.topology.action, TopologyAction::Join);
    assert!(out.topology.scores.join > out.topology.scores.aggregate);
}

#[test]
fn deviation_and_rework_emit_split_signal_and_negative_rule_gain() {
    let input = input_for(
        [0.20, 0.0],
        [0.45, 0.55],
        800,
        normal_fanout(),
        ReworkFacts {
            reworked_units: 2,
            total_units: 4,
        },
    );
    let first = evaluate_efficiency(&input).unwrap();
    let second = evaluate_efficiency(&input).unwrap();

    assert_eq!(first, second);
    assert_eq!(first.topology.action, TopologyAction::Split);
    assert!(first.topology.intensity > 0.0);
    assert!(first.rule_gain_score < 0.0);
}

#[test]
fn serialized_topology_signal_uses_canonical_snake_case_names() {
    let input = input_for(
        [0.20, 0.0],
        [0.45, 0.55],
        800,
        normal_fanout(),
        ReworkFacts {
            reworked_units: 2,
            total_units: 4,
        },
    );
    let out = evaluate_efficiency(&input).unwrap();
    let json = serde_json::to_value(&out).unwrap();

    assert_eq!(json["topology"]["action"], "split");
    assert!(json["topology"]["scores"]["aggregate"].is_number());
    assert!(json["topology"]["scores"]["disperse"].is_number());
    assert!(json["topology"]["scores"]["join"].is_number());
    assert!(json["topology"]["scores"]["split"].is_number());
}

#[test]
fn runtime_protocol_exposes_stateless_efficiency_calculus() {
    let input = input_for(
        [0.20, 0.0],
        [0.55, 0.02],
        650,
        FanoutFacts {
            active_lanes: 6,
            productive_lane_limit: 2,
            coordination_overhead_ratio: 0.30,
        },
        no_rework(),
    );
    let mut gov = Governor::new(Store::open_in_memory().unwrap());
    let line = format!(
        r#"{{"protocol":"nomosica.runtime.v1","id":7,"op":"evaluate_efficiency","payload":{}}}"#,
        serde_json::to_string(&input).unwrap()
    );

    let response = handle_line(&mut gov, &line);
    assert!(response.ok, "unexpected error: {:?}", response.error);
    let result = response.result.unwrap();
    assert_eq!(result["topology"]["action"], "join");
}

#[test]
fn turn_facts_can_project_into_optional_efficiency_assessment() {
    let mut gov = Governor::new(Store::open_in_memory().unwrap());
    gov.seed_defaults().unwrap();
    gov.bind_anchor(BindAnchorRequest {
        anchor_id: "efficiency.anchor".into(),
        origin_hint: "origin".into(),
        goal_hint: "goal".into(),
        allowed_prefixes: vec![],
        origin_vec: Some(vec![0.0, 0.0]),
        goal_vec: Some(vec![1.0, 0.0]),
        config: None,
    })
    .unwrap();

    let report = gov
        .evaluate_turn(
            "efficiency.anchor",
            TurnFacts {
                pod_id: "pod-efficiency".into(),
                summary: "rework after orthogonal drift".into(),
                state_vec: Some(vec![0.45, 0.55]),
                elapsed_ms: Some(800),
                budget_ms: Some(1_000),
                reworked_units: 2,
                total_units: 4,
                active_lanes: Some(1),
                productive_lane_limit: Some(2),
                coordination_overhead_ratio: 0.05,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();

    let efficiency = report.efficiency.expect("efficiency assessment");
    assert_eq!(efficiency.topology.action, TopologyAction::Split);
    assert!(efficiency.rule_gain_score < 0.0);
}
