use nomosica::efficiency::TopologyAction;
use nomosica::model::TurnFacts;
use nomosica::observability::OBSERVATION_SCHEMA;
use nomosica::protocol::handle_line;
use nomosica::regulator::{BindAnchorRequest, Governor};
use nomosica::store::Store;
use nomosica::synthesizer::HeuristicSynthesizer;
use std::collections::{BTreeMap, BTreeSet};

fn governed_fixture() -> Governor {
    let mut gov = Governor::new(Store::open_in_memory().unwrap());
    gov.seed_defaults().unwrap();
    gov.bind_anchor(BindAnchorRequest {
        anchor_id: "obs.anchor".into(),
        origin_hint: "origin".into(),
        goal_hint: "goal".into(),
        allowed_prefixes: vec![],
        origin_vec: Some(vec![0.0, 0.0]),
        goal_vec: Some(vec![1.0, 0.0]),
        config: None,
    })
    .unwrap();
    gov
}

fn split_facts() -> TurnFacts {
    TurnFacts {
        pod_id: "pod-observability".into(),
        summary: "orthogonal drift with rework".into(),
        state_vec: Some(vec![0.45, 0.55]),
        elapsed_ms: Some(800),
        budget_ms: Some(1_000),
        reworked_units: 2,
        total_units: 4,
        active_lanes: Some(1),
        productive_lane_limit: Some(2),
        coordination_overhead_ratio: 0.05,
        checks_passed: 1,
        ..Default::default()
    }
}

#[test]
fn evaluation_snapshot_exports_latest_metrics_and_persisted_topology_counts() {
    let mut gov = governed_fixture();
    let report = gov
        .evaluate_turn("obs.anchor", split_facts(), &HeuristicSynthesizer)
        .unwrap();
    assert_eq!(
        report.efficiency.as_ref().unwrap().topology.action,
        TopologyAction::Split
    );

    let snapshot = gov.evaluation_snapshot().unwrap();
    assert_eq!(snapshot.schema, OBSERVATION_SCHEMA);
    assert_eq!(snapshot.engine, "nomosica");
    assert_eq!(snapshot.totals.anchors, 1);
    assert_eq!(snapshot.totals.evaluations, 1);
    assert_eq!(snapshot.topology_signal_counts.split, 1);
    assert_eq!(snapshot.topology_signal_counts.total(), 1);

    let anchor = snapshot
        .anchors
        .iter()
        .find(|anchor| anchor.anchor_id == "obs.anchor")
        .expect("anchor snapshot");
    assert_eq!(anchor.eval_seq, report.eval_seq);
    assert_eq!(anchor.deviation_norm, report.deviation_norm);
    assert_eq!(anchor.radius_bound, report.radius_bound);
    assert!(anchor.deviation_pressure.is_finite());
    assert_eq!(anchor.topology_signal_counts.split, 1);

    let latest = anchor
        .latest_evaluation
        .as_ref()
        .expect("latest evaluation");
    assert_eq!(latest.pod_id, "pod-observability");
    assert_eq!(latest.topology_action, Some(TopologyAction::Split));
    assert!(latest.rule_gain_score.unwrap() < 0.0);
    assert!(latest.probe_quality.is_finite());

    assert!(
        snapshot
            .rule_gains
            .iter()
            .any(|rule| rule.rule_id == "floor.no_destructive_git" && rule.gain_ema == 1.0)
    );
    assert!(
        snapshot
            .probe_snrs
            .iter()
            .any(|probe| probe.probe_id == "probe.verification_delta" && probe.sample_count == 1)
    );
    assert!(
        snapshot
            .rule_gains
            .iter()
            .all(|rule| rule.gain_ema.is_finite())
    );
    assert!(
        snapshot
            .probe_snrs
            .iter()
            .all(|probe| probe.snr_score.is_finite())
    );

    let eval_seq_before = gov.store.get_anchor("obs.anchor").unwrap().eval_seq;
    let repeated = gov.evaluation_snapshot().unwrap();
    assert_eq!(snapshot, repeated);
    assert_eq!(
        gov.store.get_anchor("obs.anchor").unwrap().eval_seq,
        eval_seq_before
    );
}

#[test]
fn runtime_protocol_exports_snapshot_without_observability_dependencies() {
    let mut gov = governed_fixture();
    gov.evaluate_turn("obs.anchor", split_facts(), &HeuristicSynthesizer)
        .unwrap();

    let response = handle_line(
        &mut gov,
        r#"{"protocol":"nomosica.runtime.v1","id":11,"op":"evaluation_snapshot","payload":{}}"#,
    );
    assert!(response.ok, "unexpected error: {:?}", response.error);
    let result = response.result.unwrap();
    assert_eq!(result["schema"], OBSERVATION_SCHEMA);
    assert_eq!(
        result["anchors"][0]["latest_evaluation"]["topology_action"],
        "split"
    );
    assert_eq!(result["topology_signal_counts"]["split"], 1);
    assert!(result["rule_gains"].as_array().unwrap().len() >= 2);
    assert!(result["probe_snrs"].as_array().unwrap().len() >= 2);
}

#[test]
fn openmetrics_rendering_is_deterministic_bounded_and_zero_dependency() {
    let mut gov = governed_fixture();
    gov.evaluate_turn("obs.anchor", split_facts(), &HeuristicSynthesizer)
        .unwrap();
    let snapshot = gov.evaluation_snapshot().unwrap();

    let first = snapshot.to_openmetrics();
    let second = snapshot.to_openmetrics();
    assert_eq!(first, second);
    assert!(first.contains("nomosica_anchor_deviation_norm"));
    assert!(first.contains("nomosica_rule_gain"));
    assert!(first.contains("nomosica_probe_snr"));
    assert!(first.contains("# TYPE nomosica_topology_signals counter\n"));
    assert!(
        first.contains("nomosica_topology_signals_total{anchor_id=\"obs.anchor\",settlement_key=\"settle.obs.anchor\",signal=\"split\"} 1")
    );
    assert!(first.contains("nomosica_export_truncated 0"));
    assert_openmetrics_family_conformance(&first);
}

#[test]
fn topology_counts_and_latest_metrics_survive_store_reopen() {
    let unique = format!(
        "nomosica-observability-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let path = std::env::temp_dir().join(unique);
    let _ = std::fs::remove_file(&path);

    {
        let mut gov = Governor::new(Store::open(&path).unwrap());
        gov.seed_defaults().unwrap();
        gov.bind_anchor(BindAnchorRequest {
            anchor_id: "obs.anchor".into(),
            origin_hint: "origin".into(),
            goal_hint: "goal".into(),
            allowed_prefixes: vec![],
            origin_vec: Some(vec![0.0, 0.0]),
            goal_vec: Some(vec![1.0, 0.0]),
            config: None,
        })
        .unwrap();
        gov.evaluate_turn("obs.anchor", split_facts(), &HeuristicSynthesizer)
            .unwrap();
    }

    let gov = Governor::new(Store::open(&path).unwrap());
    let snapshot = gov.evaluation_snapshot().unwrap();
    assert_eq!(snapshot.topology_signal_counts.split, 1);
    let anchor = snapshot
        .anchors
        .iter()
        .find(|anchor| anchor.anchor_id == "obs.anchor")
        .expect("persisted anchor");
    assert!(anchor.deviation_norm > 0.0);
    assert_eq!(
        anchor
            .latest_evaluation
            .as_ref()
            .and_then(|latest| latest.topology_action),
        Some(TopologyAction::Split)
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
}

fn assert_openmetrics_family_conformance(text: &str) {
    assert!(text.ends_with("# EOF\n"), "exposition must end with EOF");
    let mut help_families = BTreeSet::new();
    let mut family_types = BTreeMap::new();
    let mut sample_names = Vec::new();
    let mut eof_seen = false;

    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        assert!(!eof_seen, "line {line_number} appears after EOF");
        if line == "# EOF" {
            eof_seen = true;
            continue;
        }
        if let Some(metadata) = line.strip_prefix("# HELP ") {
            let name = metadata.split_whitespace().next().unwrap_or_default();
            assert!(
                !name.is_empty(),
                "HELP line {line_number} lacks a family name"
            );
            assert!(
                help_families.insert(name.to_string()),
                "duplicate HELP metadata for {name}"
            );
        } else if let Some(metadata) = line.strip_prefix("# TYPE ") {
            let mut parts = metadata.split_whitespace();
            let name = parts.next().unwrap_or_default();
            let kind = parts.next().unwrap_or_default();
            assert!(
                !name.is_empty() && !kind.is_empty() && parts.next().is_none(),
                "malformed TYPE metadata at line {line_number}"
            );
            assert!(
                matches!(
                    kind,
                    "unknown"
                        | "counter"
                        | "gauge"
                        | "stateset"
                        | "info"
                        | "histogram"
                        | "gaugehistogram"
                        | "summary"
                ),
                "unknown TYPE {kind} at line {line_number}"
            );
            assert!(
                family_types
                    .insert(name.to_string(), kind.to_string())
                    .is_none(),
                "duplicate TYPE metadata for {name}"
            );
        } else if line.starts_with('#') {
            panic!("unexpected metadata line {line_number}: {line}");
        } else {
            let end = line.find(['{', ' ', '\t']).unwrap_or(line.len());
            assert!(end > 0, "sample line {line_number} lacks a metric name");
            sample_names.push(line[..end].to_string());
        }
    }

    assert!(eof_seen, "exposition lacks EOF");
    assert_eq!(
        help_families.len(),
        family_types.len(),
        "HELP and TYPE family sets differ"
    );
    for name in family_types.keys() {
        assert!(
            help_families.contains(name),
            "missing HELP metadata for {name}"
        );
    }
    for sample in &sample_names {
        let owners = family_types
            .iter()
            .filter(|(name, kind)| sample_belongs_to_family(sample, name, kind))
            .count();
        assert_eq!(owners, 1, "sample {sample} has no unique owning family");
    }
    for (name, kind) in &family_types {
        assert!(
            sample_names
                .iter()
                .any(|sample| sample_belongs_to_family(sample, name, kind)),
            "family {name} has no samples"
        );
    }
}

fn sample_belongs_to_family(sample: &str, family_name: &str, kind: &str) -> bool {
    if kind == "counter" {
        sample.strip_suffix("_total") == Some(family_name)
    } else {
        sample == family_name
    }
}
