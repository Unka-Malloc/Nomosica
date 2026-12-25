use nomosica::efficiency::{
    EfficiencyAssessment, EfficiencyInput, EfficiencyMeasurements, ExecutionTiming, FanoutFacts,
    GoalAnchorObservation, ReworkFacts, TopologyAction, evaluate_efficiency, evaluate_measurements,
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

fn assert_assessment_finite(out: &EfficiencyAssessment) {
    for (name, value) in [
        ("rule_gain_score", out.rule_gain_score),
        ("topology.intensity", out.topology.intensity),
        ("topology.scores.aggregate", out.topology.scores.aggregate),
        ("topology.scores.disperse", out.topology.scores.disperse),
        ("topology.scores.join", out.topology.scores.join),
        ("topology.scores.split", out.topology.scores.split),
        ("breakdown.progress_delta", out.breakdown.progress_delta),
        (
            "breakdown.progress_velocity",
            out.breakdown.progress_velocity,
        ),
        ("breakdown.elapsed_ratio", out.breakdown.elapsed_ratio),
        ("breakdown.deviation_norm", out.breakdown.deviation_norm),
        (
            "breakdown.deviation_pressure",
            out.breakdown.deviation_pressure,
        ),
        ("breakdown.probe_confidence", out.breakdown.probe_confidence),
        ("breakdown.rework_ratio", out.breakdown.rework_ratio),
        ("breakdown.fanout_pressure", out.breakdown.fanout_pressure),
        (
            "breakdown.coordination_overhead_ratio",
            out.breakdown.coordination_overhead_ratio,
        ),
    ] {
        assert!(value.is_finite(), "{name} must be finite, got {value}");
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
fn normal_budget_reports_unsaturated_deviation_pressure() {
    let input = input_for([0.20, 0.0], [0.45, 0.55], 800, normal_fanout(), no_rework());
    let out = evaluate_efficiency(&input).unwrap();

    assert_assessment_finite(&out);
    assert!(out.breakdown.deviation_pressure > 2.74);
    assert!(out.breakdown.deviation_pressure < 2.76);
}

#[test]
fn subnormal_deviation_budget_saturates_pressure_and_serializes_as_json_number() {
    let mut input = input_for([0.20, 0.0], [0.45, 0.55], 800, normal_fanout(), no_rework());
    input.anchor.deviation_budget = 1e-320;
    let first = evaluate_efficiency(&input).unwrap();
    let second = evaluate_efficiency(&input).unwrap();

    assert_eq!(first, second);
    assert_assessment_finite(&first);
    assert_eq!(first.breakdown.deviation_pressure, f64::MAX);
    assert_eq!(first.topology.action, TopologyAction::Split);
    assert_eq!(first.topology.intensity, 1.0);

    let json = serde_json::to_value(&first).unwrap();
    assert!(json["breakdown"]["deviation_pressure"].is_number());
}

#[test]
fn extreme_finite_measurements_never_emit_non_finite_derived_values() {
    let measurements = EfficiencyMeasurements {
        progress_delta: -f64::MAX,
        deviation_norm: f64::MAX,
        deviation_budget: f64::from_bits(1),
        probe_snr: 1.0,
        execution: ExecutionTiming {
            elapsed_ms: 0,
            budget_ms: 1,
        },
        rework: ReworkFacts {
            reworked_units: u32::MAX,
            total_units: u32::MAX,
        },
        fanout: FanoutFacts {
            active_lanes: u32::MAX,
            productive_lane_limit: 1,
            coordination_overhead_ratio: 1.0,
        },
        thresholds: Default::default(),
    };
    let out = evaluate_measurements(&measurements).unwrap();

    assert_assessment_finite(&out);
    assert_eq!(out.breakdown.deviation_pressure, f64::MAX);
    assert!(out.rule_gain_score >= -1.0);
    assert!(out.rule_gain_score <= 1.0);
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
