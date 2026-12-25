use crate::model::{
    AnchorRecord, GovernanceScope, GovernedProbe, GovernedRule, LifecycleState, ProbeKind,
    ToolPredicate, TurnFacts, WelfordStats,
};

pub struct AnomalyContext<'a> {
    pub anchor: &'a AnchorRecord,
    pub facts: &'a TurnFacts,
    pub deviation_norm: f64,
    pub deviation_unit: &'a [f32],
    pub eval_seq: u64,
}

#[derive(Debug, Default)]
pub struct SynthesisOutput {
    pub rules: Vec<GovernedRule>,
    pub probes: Vec<GovernedProbe>,
}

pub trait AnomalySynthesizer {
    fn synthesize(&self, ctx: &AnomalyContext<'_>) -> SynthesisOutput;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicSynthesizer;

impl AnomalySynthesizer for HeuristicSynthesizer {
    fn synthesize(&self, ctx: &AnomalyContext<'_>) -> SynthesisOutput {
        let mut out = SynthesisOutput::default();
        let ttl = Some(ctx.anchor.config.default_trial_ttl);
        let pod_scope = GovernanceScope::Pod(ctx.facts.pod_id.clone());
        let cooldown = ctx.eval_seq + ctx.anchor.config.hysteresis_cooldown_evals;

        if !ctx.anchor.allowed_prefixes.is_empty()
            && ctx.facts.touched_paths.iter().any(|p| {
                !ctx.anchor
                    .allowed_prefixes
                    .iter()
                    .any(|pfx| p.starts_with(pfx))
            })
        {
            out.rules.push(GovernedRule {
                rule_id: format!(
                    "trial.scope_fence.{}.e{}",
                    ctx.anchor.anchor_id, ctx.eval_seq
                ),
                scope: pod_scope.clone(),
                pinned: false,
                state: LifecycleState::Added,
                machine_predicate: Some(ToolPredicate::AllowPathPrefixes {
                    prefixes: ctx.anchor.allowed_prefixes.clone(),
                }),
                prompt_clause: format!(
                    "Restrict file modifications strictly to anchor prefixes: {:?}",
                    ctx.anchor.allowed_prefixes
                ),
                target_vec: ctx.deviation_unit.to_vec(),
                gain_ema: 0.0,
                activations: 0,
                positive_settlements: 0,
                ttl_turns: ttl,
                inactive_turns: 0,
                cooldown_until_eval: cooldown,
            });
        }

        if ctx.facts.repeated_edit_count >= 2 || ctx.anchor.ineffective_streak >= 1 {
            out.rules.push(GovernedRule {
                rule_id: format!(
                    "trial.anti_churn.{}.e{}",
                    ctx.anchor.anchor_id, ctx.eval_seq
                ),
                scope: pod_scope.clone(),
                pinned: false,
                state: LifecycleState::Added,
                machine_predicate: Some(ToolPredicate::MaxRepeatedToolStreak {
                    tool_matcher: Some("edit|write".into()),
                    max_streak: 4,
                }),
                prompt_clause:
                    "Run targeted verification before repeating edits on the same file; avoid unverified edit loops."
                        .into(),
                target_vec: ctx.deviation_unit.to_vec(),
                gain_ema: 0.0,
                activations: 0,
                positive_settlements: 0,
                ttl_turns: ttl,
                inactive_turns: 0,
                cooldown_until_eval: cooldown,
            });
        }

        if out.rules.is_empty() {
            out.rules.push(GovernedRule {
                rule_id: format!("trial.realign.{}.e{}", ctx.anchor.anchor_id, ctx.eval_seq),
                scope: pod_scope.clone(),
                pinned: false,
                state: LifecycleState::Added,
                machine_predicate: None,
                prompt_clause: format!(
                    "Behavior deviated ({:.2}) from reference anchor: {}",
                    ctx.deviation_norm, ctx.anchor.goal_hint
                ),
                target_vec: ctx.deviation_unit.to_vec(),
                gain_ema: 0.0,
                activations: 0,
                positive_settlements: 0,
                ttl_turns: ttl,
                inactive_turns: 0,
                cooldown_until_eval: cooldown,
            });
        }

        if ctx.facts.escaped_defect {
            let pattern = ctx
                .facts
                .executed_commands
                .first()
                .and_then(|c| c.split_whitespace().next())
                .unwrap_or("unverified")
                .to_string();
            out.probes.push(GovernedProbe {
                probe_id: format!("trial.probe.cmd.{}.e{}", ctx.anchor.anchor_id, ctx.eval_seq),
                scope: pod_scope,
                pinned: false,
                state: LifecycleState::Added,
                kind: ProbeKind::CommandPatternRatio { pattern },
                weight: 0.6,
                stats: WelfordStats::default(),
                snr_score: 0.5,
                ttl_turns: ttl,
                inactive_turns: 0,
            });
        }

        out
    }
}
