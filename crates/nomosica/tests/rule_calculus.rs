use nomosica::NomosicaError;
use nomosica::model::{
    CalculusConfig, GovernanceScope, GovernedProbe, GovernedRule, LifecycleOp, LifecycleState,
    ProbeKind, ToolPredicate, TurnFacts, WelfordStats,
};
use nomosica::protocol::handle_line;
use nomosica::regulator::{BindAnchorRequest, Governor};
use nomosica::store::Store;
use nomosica::synthesizer::HeuristicSynthesizer;

fn test_gov() -> Governor {
    let store = Store::open_in_memory().unwrap();
    let mut gov = Governor::new(store);
    gov.seed_defaults().unwrap();
    gov
}

#[test]
fn pinned_constitutional_floor_resists_deactivation_and_deletion() {
    let mut gov = test_gov();
    let err = gov
        .apply_rule_op("floor.no_destructive_git", LifecycleOp::Deactivate)
        .unwrap_err();
    assert!(matches!(err, NomosicaError::PinnedImmutable(_)));

    let err2 = gov
        .apply_rule_op("floor.no_secret_paths", LifecycleOp::Delete)
        .unwrap_err();
    assert!(matches!(err2, NomosicaError::PinnedImmutable(_)));

    let err3 = gov
        .apply_probe_op("probe.verification_delta", LifecycleOp::Deactivate)
        .unwrap_err();
    assert!(matches!(err3, NomosicaError::PinnedImmutable(_)));
}

#[test]
fn similar_anchors_cluster_into_settlement_and_reanchor_preserves_settlement_rules() {
    let mut gov = test_gov();

    let a1 = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "a1".into(),
            origin_hint: "baseline parser lexer".into(),
            goal_hint: "parser ast validation tests".into(),
            allowed_prefixes: vec!["crates/parser/".into()],
            origin_vec: Some(vec![1.0, 0.0, 0.0, 0.0]),
            goal_vec: Some(vec![1.0, 2.0, 0.0, 0.0]),
            config: None,
        })
        .unwrap();

    let a2 = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "a2".into(),
            origin_hint: "baseline parser diagnostics".into(),
            goal_hint: "parser recovery tests".into(),
            allowed_prefixes: vec!["crates/parser/".into()],
            origin_vec: Some(vec![0.95, 0.05, 0.0, 0.0]),
            goal_vec: Some(vec![1.0, 1.9, 0.1, 0.0]),
            config: None,
        })
        .unwrap();

    let a3 = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "a3".into(),
            origin_hint: "ios pairing screen".into(),
            goal_hint: "swiftui notification view".into(),
            allowed_prefixes: vec!["apps/ios/".into()],
            origin_vec: Some(vec![0.0, 0.0, 1.0, 0.0]),
            goal_vec: Some(vec![0.0, 0.0, 1.0, 2.0]),
            config: None,
        })
        .unwrap();

    assert_eq!(a1.settlement_key, a2.settlement_key);
    assert_ne!(a1.settlement_key, a3.settlement_key);

    let reanchored = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "a1".into(),
            origin_hint: "updated parser baseline".into(),
            goal_hint: "revised goal from telostate".into(),
            allowed_prefixes: vec!["crates/parser/".into()],
            origin_vec: Some(vec![1.0, 0.5, 0.0, 0.0]),
            goal_vec: Some(vec![1.0, 2.5, 0.0, 0.0]),
            config: None,
        })
        .unwrap();
    assert_eq!(reanchored.settlement_key, a1.settlement_key);
    assert_eq!(reanchored.goal_hint, "revised goal from telostate");
}

#[test]
fn failing_verification_marks_step_ineffective_even_when_vector_aligns() {
    let mut gov = test_gov();
    gov.bind_anchor(BindAnchorRequest {
        anchor_id: "a_gate".into(),
        origin_hint: "start".into(),
        goal_hint: "goal".into(),
        allowed_prefixes: vec!["src/".into()],
        origin_vec: Some(vec![0.0, 0.0, 0.0, 0.0]),
        goal_vec: Some(vec![1.0, 0.0, 0.0, 0.0]),
        config: None,
    })
    .unwrap();

    let rep = gov
        .evaluate_turn(
            "a_gate",
            TurnFacts {
                pod_id: "pod-1".into(),
                summary: "claimed goal complete".into(),
                state_vec: Some(vec![0.95, 0.0, 0.0, 0.0]),
                touched_paths: vec!["src/lib.rs".into()],
                total_tool_calls: 3,
                checks_passed: 0,
                checks_failed: 2,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();

    assert_eq!(rep.probe_quality, 0.0);
    assert!(!rep.step_effective);
}

#[test]
fn high_deviation_tightens_and_exposes_hook_neutral_predicates_then_relaxes_when_stable() {
    let mut gov = test_gov();
    let cfg = CalculusConfig {
        initial_radius: 0.35,
        stable_window: 2,
        hysteresis_cooldown_evals: 1,
        default_trial_ttl: 2,
        ..Default::default()
    };
    gov.bind_anchor(BindAnchorRequest {
        anchor_id: "a_dyn".into(),
        origin_hint: "origin".into(),
        goal_hint: "goal".into(),
        allowed_prefixes: vec!["crates/core/".into()],
        origin_vec: Some(vec![0.0, 0.0, 0.0, 0.0]),
        goal_vec: Some(vec![1.0, 0.0, 0.0, 0.0]),
        config: Some(cfg),
    })
    .unwrap();

    let drift_report = gov
        .evaluate_turn(
            "a_dyn",
            TurnFacts {
                pod_id: "pod-alpha".into(),
                summary: "drifted outside allowed scope".into(),
                state_vec: Some(vec![0.1, 0.8, 0.0, 0.0]),
                touched_paths: vec!["unrelated/other.rs".into()],
                total_tool_calls: 4,
                repeated_edit_count: 2,
                checks_passed: 1,
                prev_checks_passed: 0,
                escaped_defect: true,
                executed_commands: vec!["unsafe-script --skip".into()],
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();

    assert_eq!(drift_report.regime, "tighten");
    assert!(drift_report.anomaly_triggered);
    assert!(drift_report.radius_bound < 0.35);
    assert!(
        drift_report
            .changes
            .iter()
            .any(|c| c.target_kind == "rule" && c.op == LifecycleOp::Activate)
    );
    assert!(
        drift_report
            .changes
            .iter()
            .any(|c| c.target_kind == "probe" && c.op == LifecycleOp::Activate)
    );

    let bundle = gov.compile_bundle("a_dyn", "pod-alpha").unwrap();
    assert!(
        bundle
            .active_rule_ids
            .iter()
            .any(|id| id.starts_with("trial.scope_fence."))
    );
    assert!(
        bundle
            .machine_predicates
            .iter()
            .any(|binding| binding.rule_id.starts_with("trial.scope_fence."))
    );
    assert!(
        bundle
            .machine_predicates
            .iter()
            .any(|binding| binding.rule_id == "floor.no_destructive_git")
    );

    let steady1 = gov
        .evaluate_turn(
            "a_dyn",
            TurnFacts {
                pod_id: "pod-alpha".into(),
                summary: "back on anchor step 1".into(),
                state_vec: Some(vec![0.45, 0.02, 0.0, 0.0]),
                external_outcome_accepted: Some(true),
                touched_paths: vec!["crates/core/lib.rs".into()],
                total_tool_calls: 2,
                checks_passed: 3,
                prev_checks_passed: 1,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();
    assert!(steady1.step_effective);

    let relax_rep = gov
        .evaluate_turn(
            "a_dyn",
            TurnFacts {
                pod_id: "pod-alpha".into(),
                summary: "smooth convergence step 2".into(),
                state_vec: Some(vec![0.85, 0.01, 0.0, 0.0]),
                external_outcome_accepted: Some(true),
                touched_paths: vec!["crates/core/lib.rs".into()],
                total_tool_calls: 2,
                checks_passed: 5,
                prev_checks_passed: 3,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();

    assert_eq!(relax_rep.regime, "relax");
    assert!(relax_rep.radius_bound > steady1.radius_bound);
    assert!(
        relax_rep
            .changes
            .iter()
            .any(|c| c.op == LifecycleOp::Deactivate && !c.item_id.starts_with("floor."))
    );
}

#[test]
fn dead_constant_probe_is_automatically_deactivated_and_evicted() {
    let mut gov = test_gov();
    let cfg = CalculusConfig {
        inactive_retention_turns: 2,
        ..Default::default()
    };
    gov.bind_anchor(BindAnchorRequest {
        anchor_id: "a_probe".into(),
        origin_hint: "o".into(),
        goal_hint: "g".into(),
        allowed_prefixes: vec![],
        origin_vec: Some(vec![0.0, 0.0]),
        goal_vec: Some(vec![1.0, 0.0]),
        config: Some(cfg),
    })
    .unwrap();

    gov.add_probe(GovernedProbe {
        probe_id: "custom.dead_constant".into(),
        scope: GovernanceScope::Settlement("settle.a_probe".into()),
        pinned: false,
        state: LifecycleState::Added,
        kind: ProbeKind::CommandPatternRatio {
            pattern: "never-happens".into(),
        },
        weight: 0.2,
        stats: WelfordStats::default(),
        snr_score: 0.5,
        ttl_turns: None,
        inactive_turns: 0,
    })
    .unwrap();
    gov.apply_probe_op("custom.dead_constant", LifecycleOp::Activate)
        .unwrap();

    let resp = handle_line(
        &mut gov,
        r#"{"protocol":"nomosica.runtime.v1","id":1,"op":"describe","payload":{}}"#,
    );
    assert!(resp.ok);

    for i in 1..=6 {
        let pos = (i as f32) * 0.12;
        gov.evaluate_turn(
            "a_probe",
            TurnFacts {
                pod_id: "pod-p".into(),
                summary: format!("step {i}"),
                state_vec: Some(vec![pos, 0.05]),
                total_tool_calls: 0,
                checks_passed: i,
                prev_checks_passed: i - 1,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();
    }

    let p = gov.store.get_probe("custom.dead_constant").unwrap();
    assert_eq!(p.state, LifecycleState::Deleted);
}

#[test]
fn vector_borrowing_and_async_global_promotion_flow() {
    let mut gov = test_gov();

    let s1 = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "s1".into(),
            origin_hint: "o1".into(),
            goal_hint: "g1".into(),
            allowed_prefixes: vec!["pkg/".into()],
            origin_vec: Some(vec![0.0, 0.0, 0.0]),
            goal_vec: Some(vec![1.0, 0.0, 0.0]),
            config: None,
        })
        .unwrap();

    let mut rule = gov
        .add_rule(GovernedRule {
            rule_id: "proven.pkg_guard".into(),
            scope: GovernanceScope::Settlement(s1.settlement_key.clone()),
            pinned: false,
            state: LifecycleState::Added,
            machine_predicate: Some(ToolPredicate::AllowPathPrefixes {
                prefixes: vec!["pkg/".into()],
            }),
            prompt_clause: "Keep edits inside pkg/.".into(),
            target_vec: vec![1.0, 0.0, 0.0],
            gain_ema: 0.25,
            activations: 2,
            positive_settlements: 2,
            ttl_turns: None,
            inactive_turns: 0,
            cooldown_until_eval: 10,
        })
        .unwrap();
    rule = gov
        .apply_rule_op(&rule.rule_id, LifecycleOp::Activate)
        .unwrap();
    assert_eq!(rule.state, LifecycleState::Active);

    let rep = gov
        .evaluate_turn(
            "s1",
            TurnFacts {
                pod_id: "pod-s1".into(),
                summary: "advancing".into(),
                state_vec: Some(vec![0.5, 0.0, 0.0]),
                touched_paths: vec!["pkg/mod.rs".into()],
                total_tool_calls: 2,
                checks_passed: 2,
                prev_checks_passed: 0,
                ..Default::default()
            },
            &HeuristicSynthesizer,
        )
        .unwrap();
    assert_eq!(rep.promotion_proposals.len(), 1);

    let s2 = gov
        .bind_anchor(BindAnchorRequest {
            anchor_id: "s2".into(),
            origin_hint: "o2".into(),
            goal_hint: "g2".into(),
            allowed_prefixes: vec!["pkg/".into()],
            origin_vec: Some(vec![0.0, 1.0, 0.0]),
            goal_vec: Some(vec![0.8, 1.6, 0.0]),
            config: Some(CalculusConfig {
                settlement_affinity_threshold: 0.95,
                rule_borrow_cosine_threshold: 0.3,
                ..Default::default()
            }),
        })
        .unwrap();
    assert_ne!(s1.settlement_key, s2.settlement_key);

    let s2_bundle = gov.compile_bundle("s2", "pod-s2").unwrap();
    assert!(
        s2_bundle
            .active_rule_ids
            .iter()
            .any(|id| id.contains("proven.pkg_guard"))
    );

    let promoted = gov
        .confirm_promotion("promo.proven.pkg_guard", true)
        .unwrap();
    assert_eq!(promoted.scope, GovernanceScope::Global);
    assert!(promoted.pinned);
}
