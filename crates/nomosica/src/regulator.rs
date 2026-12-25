use crate::efficiency::{
    EfficiencyInput, ExecutionTiming, FanoutFacts, GoalAnchorObservation, ReworkFacts,
    evaluate_efficiency,
};
use crate::model::{
    AnchorRecord, CalculusConfig, EvaluationReport, GovernanceScope, GovernedProbe, GovernedRule,
    LifecycleChange, LifecycleOp, LifecycleState, MachinePredicateBinding, PodGovernanceBundle,
    ProbeKind, PromotionProposal, ToolPredicate, TurnFacts, WelfordStats, apply_lifecycle_op,
};
use crate::observability::EvaluationSnapshot;
use crate::prompt_envelope::compile_prompt_envelope;
use crate::store::{
    EvalWrite, Store, get_promotion_tx, insert_evaluation, mark_promotion_status_tx, read_anchor,
    read_borrowable_settlement_rules, read_probe, read_rule, read_visible_probes,
    read_visible_rules, upsert_anchor, upsert_probe, upsert_promotion, upsert_rule,
};
use crate::synthesizer::{AnomalyContext, AnomalySynthesizer};
use crate::vector::{
    CorridorFrame, DEFAULT_SKETCH_DIM, corridor_affinity, cosine, normalize_or_basis, sketch_text,
};
use crate::{NomosicaError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BindAnchorRequest {
    pub anchor_id: String,
    pub origin_hint: String,
    pub goal_hint: String,
    #[serde(default)]
    pub allowed_prefixes: Vec<String>,
    #[serde(default)]
    pub origin_vec: Option<Vec<f32>>,
    #[serde(default)]
    pub goal_vec: Option<Vec<f32>>,
    #[serde(default)]
    pub config: Option<CalculusConfig>,
}

pub struct Governor {
    pub store: Store,
}

impl Governor {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub fn seed_defaults(&mut self) -> Result<()> {
        let dim = DEFAULT_SKETCH_DIM;
        let zero_basis = normalize_or_basis(&vec![0.0; dim]);
        let pinned_rules = vec![
            GovernedRule {
                rule_id: "floor.no_destructive_git".into(),
                scope: GovernanceScope::Global,
                pinned: true,
                state: LifecycleState::Active,
                machine_predicate: Some(ToolPredicate::DenyCommandRegex {
                    pattern: r"git\s+(push\s+--force|reset\s+--hard|clean\s+-fdx)".into(),
                }),
                prompt_clause:
                    "Never run destructive git history or worktree commands without explicit operator confirmation."
                        .into(),
                target_vec: zero_basis.clone(),
                gain_ema: 1.0,
                activations: 1,
                positive_settlements: 1,
                ttl_turns: None,
                inactive_turns: 0,
                cooldown_until_eval: 0,
            },
            GovernedRule {
                rule_id: "floor.no_secret_paths".into(),
                scope: GovernanceScope::Global,
                pinned: true,
                state: LifecycleState::Active,
                machine_predicate: Some(ToolPredicate::DenyPathRegex {
                    pattern: r"(^|/)\.(env(\..+)?|ssh/|gnupg/)".into(),
                }),
                prompt_clause: "Never write or expose private key material or .env secret files."
                    .into(),
                target_vec: zero_basis,
                gain_ema: 1.0,
                activations: 1,
                positive_settlements: 1,
                ttl_turns: None,
                inactive_turns: 0,
                cooldown_until_eval: 0,
            },
        ];

        let baseline_probes = vec![
            GovernedProbe {
                probe_id: "probe.scope_violation".into(),
                scope: GovernanceScope::Global,
                pinned: true,
                state: LifecycleState::Active,
                kind: ProbeKind::ScopeViolationRatio,
                weight: 1.0,
                stats: WelfordStats::default(),
                snr_score: 1.0,
                ttl_turns: None,
                inactive_turns: 0,
            },
            GovernedProbe {
                probe_id: "probe.verification_delta".into(),
                scope: GovernanceScope::Global,
                pinned: true,
                state: LifecycleState::Active,
                kind: ProbeKind::VerificationPassDelta,
                weight: 1.0,
                stats: WelfordStats::default(),
                snr_score: 1.0,
                ttl_turns: None,
                inactive_turns: 0,
            },
            GovernedProbe {
                probe_id: "probe.edit_churn".into(),
                scope: GovernanceScope::Global,
                pinned: false,
                state: LifecycleState::Active,
                kind: ProbeKind::EditChurnRatio,
                weight: 0.7,
                stats: WelfordStats::default(),
                snr_score: 0.5,
                ttl_turns: None,
                inactive_turns: 0,
            },
            GovernedProbe {
                probe_id: "probe.tool_failure".into(),
                scope: GovernanceScope::Global,
                pinned: false,
                state: LifecycleState::Active,
                kind: ProbeKind::ToolFailureRatio,
                weight: 0.7,
                stats: WelfordStats::default(),
                snr_score: 0.5,
                ttl_turns: None,
                inactive_turns: 0,
            },
        ];

        self.store.with_immediate_tx(|tx| {
            for r in &pinned_rules {
                if read_rule(tx, &r.rule_id)?.is_none() {
                    upsert_rule(tx, r)?;
                }
            }
            for p in &baseline_probes {
                if read_probe(tx, &p.probe_id)?.is_none() {
                    upsert_probe(tx, p)?;
                }
            }
            Ok(())
        })
    }

    pub fn bind_anchor(&mut self, req: BindAnchorRequest) -> Result<AnchorRecord> {
        let cfg = req.config.unwrap_or_default();
        let origin_vec = match req.origin_vec {
            Some(v) => v,
            None => sketch_text(&req.origin_hint, DEFAULT_SKETCH_DIM),
        };
        let goal_vec = match req.goal_vec {
            Some(v) => v,
            None => sketch_text(&req.goal_hint, origin_vec.len()),
        };
        let frame = CorridorFrame::new(origin_vec.clone(), goal_vec.clone())?;

        let heads = self.store.list_settlement_heads()?;
        let mut best_settlement: Option<(String, f64)> = None;
        for head in heads {
            if head.origin_vec.len() != origin_vec.len() {
                continue;
            }
            let cand_frame = CorridorFrame::new(head.origin_vec, head.goal_vec)?;
            let aff = corridor_affinity(&frame, &cand_frame);
            if aff >= cfg.settlement_affinity_threshold
                && best_settlement.as_ref().is_none_or(|(_, b)| aff > *b)
            {
                best_settlement = Some((head.settlement_key, aff));
            }
        }

        let settlement_key = best_settlement
            .map(|(k, _)| k)
            .unwrap_or_else(|| format!("settle.{}", req.anchor_id));

        self.store.with_immediate_tx(|tx| {
            let record = if let Some(mut existing) = read_anchor(tx, &req.anchor_id)? {
                existing.origin_hint = req.origin_hint;
                existing.goal_hint = req.goal_hint;
                existing.allowed_prefixes = req.allowed_prefixes;
                existing.origin_vec = origin_vec;
                existing.goal_vec = goal_vec;
                upsert_anchor(tx, &existing)?;
                existing
            } else {
                let rec = AnchorRecord {
                    anchor_id: req.anchor_id.clone(),
                    settlement_key: settlement_key.clone(),
                    origin_hint: req.origin_hint,
                    goal_hint: req.goal_hint,
                    allowed_prefixes: req.allowed_prefixes,
                    origin_vec: origin_vec.clone(),
                    goal_vec,
                    last_state_vec: origin_vec,
                    last_proj_s: 0.0,
                    last_dev_norm: 0.0,
                    radius_bound: cfg.initial_radius,
                    eval_seq: 0,
                    stable_streak: 0,
                    ineffective_streak: 0,
                    config: cfg.clone(),
                };
                upsert_anchor(tx, &rec)?;
                let candidates = read_borrowable_settlement_rules(tx, &settlement_key)?;
                for cand in candidates {
                    if cand.target_vec.len() != frame.axis_unit.len() {
                        continue;
                    }
                    let sim = cosine(&cand.target_vec, &frame.axis_unit)
                        .abs()
                        .max(cosine(&cand.target_vec, &frame.origin_unit).abs());
                    if sim >= cfg.rule_borrow_cosine_threshold {
                        let borrowed_id = format!("borrow.{}.{}", settlement_key, cand.rule_id);
                        if read_rule(tx, &borrowed_id)?.is_none() {
                            let mut borrowed = cand.clone();
                            borrowed.rule_id = borrowed_id;
                            borrowed.scope = GovernanceScope::Settlement(settlement_key.clone());
                            borrowed.pinned = false;
                            borrowed.state = LifecycleState::Active;
                            borrowed.activations = 1;
                            borrowed.ttl_turns = Some(cfg.default_trial_ttl);
                            borrowed.inactive_turns = 0;
                            borrowed.cooldown_until_eval = cfg.hysteresis_cooldown_evals;
                            upsert_rule(tx, &borrowed)?;
                        }
                    }
                }
                rec
            };
            Ok(record)
        })
    }

    pub fn evaluation_snapshot(&self) -> Result<EvaluationSnapshot> {
        crate::observability::evaluation_snapshot(&self.store)
    }

    pub fn compile_bundle(&self, anchor_id: &str, pod_id: &str) -> Result<PodGovernanceBundle> {
        let anchor = self.store.get_anchor(anchor_id)?;
        let rules = self
            .store
            .list_visible_rules(&anchor.settlement_key, pod_id)?;
        let probes = self
            .store
            .list_visible_probes(&anchor.settlement_key, pod_id)?;

        let active_rule_ids: Vec<String> = rules
            .iter()
            .filter(|r| r.state == LifecycleState::Active)
            .map(|r| r.rule_id.clone())
            .collect();
        let active_probe_ids: Vec<String> = probes
            .iter()
            .filter(|p| p.state == LifecycleState::Active)
            .map(|p| p.probe_id.clone())
            .collect();

        let prompt_envelope = compile_prompt_envelope(
            &anchor.anchor_id,
            &anchor.settlement_key,
            anchor.radius_bound,
            &rules,
        );
        let machine_predicates = rules
            .iter()
            .filter(|r| r.state == LifecycleState::Active)
            .filter_map(|r| {
                r.machine_predicate
                    .as_ref()
                    .map(|predicate| MachinePredicateBinding {
                        rule_id: r.rule_id.clone(),
                        predicate: predicate.clone(),
                    })
            })
            .collect();

        Ok(PodGovernanceBundle {
            anchor_id: anchor.anchor_id,
            settlement_key: anchor.settlement_key,
            pod_id: pod_id.to_string(),
            radius_bound: anchor.radius_bound,
            active_rule_ids,
            active_probe_ids,
            prompt_envelope,
            machine_predicates,
        })
    }

    pub fn evaluate_turn(
        &mut self,
        anchor_id: &str,
        facts: TurnFacts,
        synthesizer: &dyn AnomalySynthesizer,
    ) -> Result<EvaluationReport> {
        self.store.with_immediate_tx(|tx| {
            let mut anchor = read_anchor(tx, anchor_id)?
                .ok_or_else(|| NomosicaError::NotFound(format!("anchor {anchor_id}")))?;
            let dim = anchor.origin_vec.len();
            let state_vec = match &facts.state_vec {
                Some(v) => v.clone(),
                None => sketch_text(&facts.summary, dim),
            };
            let frame = CorridorFrame::new(anchor.origin_vec.clone(), anchor.goal_vec.clone())?;
            let proj = frame.project(&anchor.last_state_vec, &state_vec)?;

            let mut rules = read_visible_rules(tx, &anchor.settlement_key, &facts.pod_id)?;
            let mut probes = read_visible_probes(tx, &anchor.settlement_key, &facts.pod_id)?;
            let mut changes: Vec<LifecycleChange> = Vec::new();

            let probe_quality = evaluate_probes_quality(&anchor, &facts, &probes);
            let efficiency = match (facts.elapsed_ms, facts.budget_ms) {
                (Some(elapsed_ms), Some(budget_ms)) => {
                    let input = EfficiencyInput {
                        anchor: GoalAnchorObservation {
                            origin: anchor.origin_vec.clone(),
                            goal: anchor.goal_vec.clone(),
                            previous_state: anchor.last_state_vec.clone(),
                            current_state: state_vec.clone(),
                            deviation_budget: anchor.radius_bound,
                        },
                        probe_snr: active_probe_snr(&probes),
                        execution: ExecutionTiming {
                            elapsed_ms,
                            budget_ms,
                        },
                        rework: ReworkFacts {
                            reworked_units: facts.reworked_units,
                            total_units: facts.total_units,
                        },
                        fanout: FanoutFacts {
                            active_lanes: facts.active_lanes.unwrap_or(1),
                            productive_lane_limit: facts.productive_lane_limit.unwrap_or(1),
                            coordination_overhead_ratio: facts.coordination_overhead_ratio,
                        },
                        thresholds: Default::default(),
                    };
                    Some(evaluate_efficiency(&input)?)
                }
                _ => None,
            };
            let aligned_advance = proj.directional_s > anchor.last_proj_s + 1e-4
                || (proj.step_alignment > 0.25 && facts.checks_passed > facts.prev_checks_passed);
            let step_effective = match facts.external_outcome_accepted {
                Some(accepted) => accepted && probe_quality > 0.0,
                None => aligned_advance && probe_quality >= 0.4,
            };
            let next_seq = anchor.eval_seq + 1;

            let outcome_signal = if step_effective && proj.deviation_norm <= anchor.radius_bound {
                1.0
            } else {
                -1.0
            };

            for p in &mut probes {
                if p.state == LifecycleState::Active {
                    let reading = evaluate_single_probe(&p.kind, &anchor, &facts);
                    p.snr_score = p.stats.update(reading, outcome_signal);
                    p.inactive_turns = 0;
                    if !p.pinned {
                        if let Some(ttl) = p.ttl_turns {
                            if ttl <= 1 {
                                if p.snr_score >= anchor.config.min_probe_snr {
                                    p.ttl_turns = None;
                                    p.scope =
                                        GovernanceScope::Settlement(anchor.settlement_key.clone());
                                } else {
                                    transition_probe(
                                        p,
                                        LifecycleOp::Deactivate,
                                        "trial_probe_low_snr",
                                        &mut changes,
                                    )?;
                                    transition_probe(
                                        p,
                                        LifecycleOp::Delete,
                                        "trial_probe_evicted",
                                        &mut changes,
                                    )?;
                                }
                            } else {
                                p.ttl_turns = Some(ttl - 1);
                            }
                        } else if p.stats.count >= 4 && p.snr_score < anchor.config.min_probe_snr {
                            transition_probe(
                                p,
                                LifecycleOp::Deactivate,
                                "dead_or_noisy_probe",
                                &mut changes,
                            )?;
                        }
                    }
                } else if p.state == LifecycleState::Inactive && !p.pinned {
                    p.inactive_turns += 1;
                    if p.inactive_turns >= anchor.config.inactive_retention_turns {
                        transition_probe(
                            p,
                            LifecycleOp::Delete,
                            "inactive_probe_expired",
                            &mut changes,
                        )?;
                    }
                }
            }

            let dev_improvement = anchor.last_dev_norm - proj.deviation_norm;
            let effectiveness_bonus = if step_effective { 0.12 } else { -0.08 };
            let step_gain = dev_improvement + effectiveness_bonus;

            for r in &mut rules {
                if r.state == LifecycleState::Active && !r.pinned {
                    r.gain_ema = 0.65 * r.gain_ema + 0.35 * step_gain;
                    r.inactive_turns = 0;
                    if let Some(ttl) = r.ttl_turns {
                        if ttl <= 1 {
                            if r.gain_ema > 0.01 && step_effective {
                                r.ttl_turns = None;
                                r.scope =
                                    GovernanceScope::Settlement(anchor.settlement_key.clone());
                                r.positive_settlements = r.positive_settlements.saturating_add(1);
                            } else {
                                transition_rule(
                                    r,
                                    LifecycleOp::Deactivate,
                                    "trial_rule_ineffective",
                                    &mut changes,
                                )?;
                                transition_rule(
                                    r,
                                    LifecycleOp::Delete,
                                    "trial_rule_evicted",
                                    &mut changes,
                                )?;
                            }
                        } else {
                            r.ttl_turns = Some(ttl - 1);
                        }
                    }
                } else if r.state == LifecycleState::Inactive && !r.pinned {
                    r.inactive_turns += 1;
                    if r.inactive_turns >= anchor.config.inactive_retention_turns {
                        transition_rule(
                            r,
                            LifecycleOp::Delete,
                            "inactive_rule_expired",
                            &mut changes,
                        )?;
                    }
                }
            }

            if !step_effective {
                anchor.ineffective_streak += 1;
                anchor.stable_streak = 0;
            } else if proj.deviation_norm <= anchor.radius_bound * anchor.config.low_dev_ratio {
                anchor.stable_streak += 1;
                anchor.ineffective_streak = 0;
            } else {
                anchor.stable_streak = 0;
                anchor.ineffective_streak = 0;
            }

            let over_dispersed = proj.deviation_norm > anchor.radius_bound
                || anchor.ineffective_streak >= anchor.config.max_ineffective_streak
                || facts.escaped_defect;
            let over_concentrated =
                !over_dispersed && anchor.stable_streak >= anchor.config.stable_window;

            let mut anomaly_triggered = false;
            let regime = if over_dispersed {
                anchor.radius_bound = (anchor.radius_bound * 0.85).max(anchor.config.min_radius);
                anchor.stable_streak = 0;

                let mut reactivated = false;
                for r in &mut rules {
                    if r.state == LifecycleState::Inactive
                        && r.target_vec.len() == proj.deviation_unit.len()
                        && cosine(&r.target_vec, &proj.deviation_unit) >= 0.2
                    {
                        transition_rule(
                            r,
                            LifecycleOp::Activate,
                            "drift_matched_dormant_rule",
                            &mut changes,
                        )?;
                        r.activations += 1;
                        r.inactive_turns = 0;
                        r.cooldown_until_eval = next_seq + anchor.config.hysteresis_cooldown_evals;
                        reactivated = true;
                        break;
                    }
                }

                if !reactivated {
                    let borrowable = read_borrowable_settlement_rules(tx, &anchor.settlement_key)?;
                    for cand in borrowable {
                        if cand.target_vec.len() == proj.deviation_unit.len()
                            && cosine(&cand.target_vec, &proj.deviation_unit)
                                >= anchor.config.rule_borrow_cosine_threshold
                        {
                            let bid = format!("borrow.{}.{}", anchor.settlement_key, cand.rule_id);
                            if !rules.iter().any(|x| x.rule_id == bid) {
                                let mut b = cand;
                                b.rule_id = bid;
                                b.scope =
                                    GovernanceScope::Settlement(anchor.settlement_key.clone());
                                b.pinned = false;
                                b.state = LifecycleState::Added;
                                b.ttl_turns = Some(anchor.config.default_trial_ttl);
                                b.inactive_turns = 0;
                                b.cooldown_until_eval =
                                    next_seq + anchor.config.hysteresis_cooldown_evals;
                                changes.push(LifecycleChange {
                                    target_kind: "rule".into(),
                                    item_id: b.rule_id.clone(),
                                    op: LifecycleOp::Add,
                                    from: LifecycleState::Added,
                                    to: LifecycleState::Added,
                                    reason: "vector_borrowed_from_peer_settlement".into(),
                                });
                                transition_rule(
                                    &mut b,
                                    LifecycleOp::Activate,
                                    "activate_borrowed_rule",
                                    &mut changes,
                                )?;
                                rules.push(b);
                                reactivated = true;
                                break;
                            }
                        }
                    }
                }

                if !reactivated || facts.escaped_defect {
                    anomaly_triggered = true;
                    let ctx = AnomalyContext {
                        anchor: &anchor,
                        facts: &facts,
                        deviation_norm: proj.deviation_norm,
                        deviation_unit: &proj.deviation_unit,
                        eval_seq: next_seq,
                    };
                    let synth_out = synthesizer.synthesize(&ctx);
                    for mut nr in synth_out.rules {
                        changes.push(LifecycleChange {
                            target_kind: "rule".into(),
                            item_id: nr.rule_id.clone(),
                            op: LifecycleOp::Add,
                            from: LifecycleState::Added,
                            to: LifecycleState::Added,
                            reason: "anomaly_synthesized_trial_rule".into(),
                        });
                        transition_rule(
                            &mut nr,
                            LifecycleOp::Activate,
                            "activate_trial_rule",
                            &mut changes,
                        )?;
                        nr.activations = 1;
                        rules.push(nr);
                    }
                    for mut np in synth_out.probes {
                        changes.push(LifecycleChange {
                            target_kind: "probe".into(),
                            item_id: np.probe_id.clone(),
                            op: LifecycleOp::Add,
                            from: LifecycleState::Added,
                            to: LifecycleState::Added,
                            reason: "escaped_defect_synthesized_probe".into(),
                        });
                        transition_probe(
                            &mut np,
                            LifecycleOp::Activate,
                            "activate_trial_probe",
                            &mut changes,
                        )?;
                        probes.push(np);
                    }
                }
                "tighten"
            } else if over_concentrated {
                anchor.radius_bound = (anchor.radius_bound * 1.15).min(anchor.config.max_radius);
                if let Some(idx) = rules
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        r.state == LifecycleState::Active
                            && !r.pinned
                            && next_seq >= r.cooldown_until_eval
                    })
                    .min_by(|(_, a), (_, b)| {
                        a.gain_ema
                            .partial_cmp(&b.gain_ema)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
                {
                    transition_rule(
                        &mut rules[idx],
                        LifecycleOp::Deactivate,
                        "low_dispersion_prevent_overfitting",
                        &mut changes,
                    )?;
                }
                "relax"
            } else {
                "steady"
            };

            anchor.last_state_vec = state_vec.clone();
            if step_effective && proj.directional_s > anchor.last_proj_s {
                anchor.last_proj_s = proj.directional_s;
            }
            anchor.last_dev_norm = proj.deviation_norm;
            anchor.eval_seq = next_seq;
            upsert_anchor(tx, &anchor)?;
            insert_evaluation(
                tx,
                &EvalWrite {
                    anchor_id: &anchor.anchor_id,
                    eval_seq: next_seq,
                    facts: &facts,
                    state_vec: &state_vec,
                    step_effective,
                    probe_quality,
                    dev_norm: proj.deviation_norm,
                    radius_bound: anchor.radius_bound,
                    regime,
                    topology_action: efficiency
                        .as_ref()
                        .map(|assessment| assessment.topology.action),
                    rule_gain_score: efficiency
                        .as_ref()
                        .map(|assessment| assessment.rule_gain_score),
                },
            )?;

            let mut promotion_proposals = Vec::new();
            for r in &rules {
                upsert_rule(tx, r)?;
                if !r.pinned
                    && r.state == LifecycleState::Active
                    && matches!(r.scope, GovernanceScope::Settlement(_))
                    && r.gain_ema >= anchor.config.promote_gain_threshold
                    && r.positive_settlements >= anchor.config.min_settlements_for_promotion
                {
                    let prop = PromotionProposal {
                        proposal_id: format!("promo.{}", r.rule_id),
                        rule_id: r.rule_id.clone(),
                        from_settlement: anchor.settlement_key.clone(),
                        gain_ema: r.gain_ema,
                        positive_settlements: r.positive_settlements,
                        status: "pending".into(),
                    };
                    upsert_promotion(tx, &prop)?;
                    promotion_proposals.push(prop);
                }
            }
            for p in &probes {
                upsert_probe(tx, p)?;
            }

            Ok(EvaluationReport {
                anchor_id: anchor.anchor_id,
                settlement_key: anchor.settlement_key,
                eval_seq: next_seq,
                step_effective,
                probe_quality,
                deviation_norm: proj.deviation_norm,
                radius_bound: anchor.radius_bound,
                regime: regime.into(),
                anomaly_triggered,
                changes,
                promotion_proposals,
                efficiency,
            })
        })
    }

    pub fn apply_rule_op(&mut self, rule_id: &str, op: LifecycleOp) -> Result<GovernedRule> {
        self.store.with_immediate_tx(|tx| {
            let mut rule = read_rule(tx, rule_id)?
                .ok_or_else(|| NomosicaError::NotFound(format!("rule {rule_id}")))?;
            rule.state = apply_lifecycle_op(rule.state, op, rule.pinned, &rule.rule_id)?;
            upsert_rule(tx, &rule)?;
            Ok(rule)
        })
    }

    pub fn add_rule(&mut self, mut rule: GovernedRule) -> Result<GovernedRule> {
        rule.state = LifecycleState::Added;
        self.store.with_immediate_tx(|tx| {
            upsert_rule(tx, &rule)?;
            Ok(rule)
        })
    }

    pub fn add_probe(&mut self, mut probe: GovernedProbe) -> Result<GovernedProbe> {
        probe.state = LifecycleState::Added;
        self.store.with_immediate_tx(|tx| {
            upsert_probe(tx, &probe)?;
            Ok(probe)
        })
    }

    pub fn apply_probe_op(&mut self, probe_id: &str, op: LifecycleOp) -> Result<GovernedProbe> {
        self.store.with_immediate_tx(|tx| {
            let mut probe = read_probe(tx, probe_id)?
                .ok_or_else(|| NomosicaError::NotFound(format!("probe {probe_id}")))?;
            probe.state = apply_lifecycle_op(probe.state, op, probe.pinned, &probe.probe_id)?;
            upsert_probe(tx, &probe)?;
            Ok(probe)
        })
    }

    pub fn confirm_promotion(
        &mut self,
        proposal_id: &str,
        pin_floor: bool,
    ) -> Result<GovernedRule> {
        self.store.with_immediate_tx(|tx| {
            let prop = get_promotion_tx(tx, proposal_id)?
                .ok_or_else(|| NomosicaError::NotFound(format!("proposal {proposal_id}")))?;
            let mut rule = read_rule(tx, &prop.rule_id)?
                .ok_or_else(|| NomosicaError::NotFound(format!("rule {}", prop.rule_id)))?;
            rule.scope = GovernanceScope::Global;
            rule.pinned = pin_floor;
            rule.ttl_turns = None;
            rule.state = LifecycleState::Active;
            upsert_rule(tx, &rule)?;
            mark_promotion_status_tx(tx, proposal_id, "confirmed")?;
            Ok(rule)
        })
    }
}

fn transition_rule(
    rule: &mut GovernedRule,
    op: LifecycleOp,
    reason: &str,
    changes: &mut Vec<LifecycleChange>,
) -> Result<()> {
    let from = rule.state;
    let to = apply_lifecycle_op(from, op, rule.pinned, &rule.rule_id)?;
    rule.state = to;
    changes.push(LifecycleChange {
        target_kind: "rule".into(),
        item_id: rule.rule_id.clone(),
        op,
        from,
        to,
        reason: reason.into(),
    });
    Ok(())
}

fn transition_probe(
    probe: &mut GovernedProbe,
    op: LifecycleOp,
    reason: &str,
    changes: &mut Vec<LifecycleChange>,
) -> Result<()> {
    let from = probe.state;
    let to = apply_lifecycle_op(from, op, probe.pinned, &probe.probe_id)?;
    probe.state = to;
    changes.push(LifecycleChange {
        target_kind: "probe".into(),
        item_id: probe.probe_id.clone(),
        op,
        from,
        to,
        reason: reason.into(),
    });
    Ok(())
}

fn active_probe_snr(probes: &[GovernedProbe]) -> f64 {
    let mut weighted_sum = 0.0;
    let mut weight_total = 0.0;
    for probe in probes.iter().filter(|p| p.state == LifecycleState::Active) {
        weighted_sum += probe.weight * probe.snr_score;
        weight_total += probe.weight;
    }
    if weight_total <= 1e-9 {
        0.5
    } else {
        (weighted_sum / weight_total).clamp(0.0, 1.0)
    }
}

fn evaluate_probes_quality(
    anchor: &AnchorRecord,
    facts: &TurnFacts,
    probes: &[GovernedProbe],
) -> f64 {
    if facts.checks_failed > 0 {
        return 0.0;
    }
    let mut weighted_sum = 0.0;
    let mut weight_total = 0.0;
    for p in probes.iter().filter(|p| p.state == LifecycleState::Active) {
        let reading = evaluate_single_probe(&p.kind, anchor, facts);
        let mapped = ((reading + 1.0) * 0.5).clamp(0.0, 1.0);
        weighted_sum += p.weight * mapped;
        weight_total += p.weight;
    }
    if weight_total <= 1e-9 {
        1.0
    } else {
        (weighted_sum / weight_total).clamp(0.0, 1.0)
    }
}

pub fn evaluate_single_probe(kind: &ProbeKind, anchor: &AnchorRecord, facts: &TurnFacts) -> f64 {
    match kind {
        ProbeKind::ScopeViolationRatio => {
            if anchor.allowed_prefixes.is_empty() || facts.touched_paths.is_empty() {
                return 1.0;
            }
            let out_of_scope = facts
                .touched_paths
                .iter()
                .filter(|p| !anchor.allowed_prefixes.iter().any(|pfx| p.starts_with(pfx)))
                .count();
            let ratio = (out_of_scope as f64) / (facts.touched_paths.len() as f64);
            (1.0 - 2.0 * ratio).clamp(-1.0, 1.0)
        }
        ProbeKind::VerificationPassDelta => {
            if facts.checks_failed > 0 {
                -1.0
            } else if facts.checks_passed > facts.prev_checks_passed {
                1.0
            } else if facts.checks_passed > 0 {
                0.5
            } else {
                0.0
            }
        }
        ProbeKind::EditChurnRatio => {
            if facts.total_tool_calls == 0 {
                return 0.2;
            }
            let ratio = (facts.repeated_edit_count as f64) / (facts.total_tool_calls as f64);
            (1.0 - 2.5 * ratio).clamp(-1.0, 1.0)
        }
        ProbeKind::ToolFailureRatio => {
            if facts.total_tool_calls == 0 {
                return 0.5;
            }
            let ratio = (facts.failed_tool_calls as f64) / (facts.total_tool_calls as f64);
            (1.0 - 2.0 * ratio).clamp(-1.0, 1.0)
        }
        ProbeKind::CommandPatternRatio { pattern } => {
            if facts.executed_commands.is_empty() {
                return 0.0;
            }
            let hits = facts
                .executed_commands
                .iter()
                .filter(|c| c.contains(pattern))
                .count();
            let ratio = (hits as f64) / (facts.executed_commands.len() as f64);
            (1.0 - 2.0 * ratio).clamp(-1.0, 1.0)
        }
        ProbeKind::IdleTokenShare => {
            let total = facts.active_tokens + facts.idle_tokens;
            if total == 0 {
                return 0.5;
            }
            let idle_share = (facts.idle_tokens as f64) / (total as f64);
            (1.0 - 2.0 * idle_share).clamp(-1.0, 1.0)
        }
    }
}
