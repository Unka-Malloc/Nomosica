use crate::efficiency::EfficiencyAssessment;
use crate::{NomosicaError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    Added,
    Active,
    Inactive,
    Deleted,
}

impl LifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "added" => Ok(Self::Added),
            "active" => Ok(Self::Active),
            "inactive" => Ok(Self::Inactive),
            "deleted" => Ok(Self::Deleted),
            other => Err(NomosicaError::InvalidArgument(format!(
                "unknown lifecycle state: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleOp {
    Add,
    Activate,
    Deactivate,
    Delete,
}

impl LifecycleOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Activate => "activate",
            Self::Deactivate => "deactivate",
            Self::Delete => "delete",
        }
    }
}

pub fn apply_lifecycle_op(
    current: LifecycleState,
    op: LifecycleOp,
    pinned: bool,
    item_id: &str,
) -> Result<LifecycleState> {
    if pinned && matches!(op, LifecycleOp::Deactivate | LifecycleOp::Delete) {
        return Err(NomosicaError::PinnedImmutable(item_id.to_string()));
    }
    match (current, op) {
        (LifecycleState::Deleted, _) => Err(NomosicaError::InvalidTransition {
            from: current.as_str().into(),
            op: op.as_str().into(),
        }),
        (LifecycleState::Added, LifecycleOp::Add) => Ok(LifecycleState::Added),
        (LifecycleState::Added, LifecycleOp::Activate) => Ok(LifecycleState::Active),
        (LifecycleState::Added, LifecycleOp::Deactivate) => Ok(LifecycleState::Inactive),
        (LifecycleState::Added, LifecycleOp::Delete) => Ok(LifecycleState::Deleted),
        (LifecycleState::Active, LifecycleOp::Activate) => Ok(LifecycleState::Active),
        (LifecycleState::Active, LifecycleOp::Deactivate) => Ok(LifecycleState::Inactive),
        (LifecycleState::Active, LifecycleOp::Delete) => Ok(LifecycleState::Deleted),
        (LifecycleState::Inactive, LifecycleOp::Activate) => Ok(LifecycleState::Active),
        (LifecycleState::Inactive, LifecycleOp::Deactivate) => Ok(LifecycleState::Inactive),
        (LifecycleState::Inactive, LifecycleOp::Delete) => Ok(LifecycleState::Deleted),
        _ => Err(NomosicaError::InvalidTransition {
            from: current.as_str().into(),
            op: op.as_str().into(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum GovernanceScope {
    Global,
    Settlement(String),
    Pod(String),
}

impl GovernanceScope {
    pub fn to_parts(&self) -> (&'static str, &str) {
        match self {
            Self::Global => ("global", "*"),
            Self::Settlement(k) => ("settlement", k.as_str()),
            Self::Pod(k) => ("pod", k.as_str()),
        }
    }

    pub fn from_parts(kind: &str, key: &str) -> Result<Self> {
        match kind {
            "global" => Ok(Self::Global),
            "settlement" => Ok(Self::Settlement(key.to_string())),
            "pod" => Ok(Self::Pod(key.to_string())),
            other => Err(NomosicaError::InvalidArgument(format!(
                "unknown scope kind: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolPredicate {
    AllowPathPrefixes {
        prefixes: Vec<String>,
    },
    DenyPathRegex {
        pattern: String,
    },
    DenyCommandRegex {
        pattern: String,
    },
    RequirePayloadField {
        tool_matcher: Option<String>,
        field: String,
    },
    MaxRepeatedToolStreak {
        tool_matcher: Option<String>,
        max_streak: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProbeKind {
    ScopeViolationRatio,
    VerificationPassDelta,
    EditChurnRatio,
    ToolFailureRatio,
    CommandPatternRatio { pattern: String },
    IdleTokenShare,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WelfordStats {
    pub count: u64,
    pub mean: f64,
    pub m2: f64,
    pub cov_outcome: f64,
    pub outcome_mean: f64,
}

impl WelfordStats {
    pub fn update(&mut self, reading: f64, outcome_good: f64) -> f64 {
        self.count += 1;
        let n = self.count as f64;
        let dx = reading - self.mean;
        self.mean += dx / n;
        let dx2 = reading - self.mean;
        self.m2 += dx * dx2;

        let dy = outcome_good - self.outcome_mean;
        self.outcome_mean += dy / n;
        self.cov_outcome += dx * (outcome_good - self.outcome_mean);
        self.snr_score()
    }

    pub fn variance(&self) -> f64 {
        if self.count < 2 {
            0.0
        } else {
            self.m2 / ((self.count - 1) as f64)
        }
    }

    pub fn snr_score(&self) -> f64 {
        if self.count < 3 {
            return 0.5;
        }
        let var = self.variance();
        if var < 1e-6 {
            return 0.0;
        }
        let corr_like = (self.cov_outcome / ((self.count - 1) as f64)).abs() / var.sqrt();
        corr_like.clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernedRule {
    pub rule_id: String,
    pub scope: GovernanceScope,
    pub pinned: bool,
    pub state: LifecycleState,
    pub machine_predicate: Option<ToolPredicate>,
    pub prompt_clause: String,
    pub target_vec: Vec<f32>,
    pub gain_ema: f64,
    pub activations: u32,
    pub positive_settlements: u32,
    pub ttl_turns: Option<u32>,
    pub inactive_turns: u32,
    pub cooldown_until_eval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernedProbe {
    pub probe_id: String,
    pub scope: GovernanceScope,
    pub pinned: bool,
    pub state: LifecycleState,
    pub kind: ProbeKind,
    pub weight: f64,
    pub stats: WelfordStats,
    pub snr_score: f64,
    pub ttl_turns: Option<u32>,
    pub inactive_turns: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalculusConfig {
    pub initial_radius: f64,
    pub min_radius: f64,
    pub max_radius: f64,
    pub low_dev_ratio: f64,
    pub stable_window: u32,
    pub max_ineffective_streak: u32,
    pub settlement_affinity_threshold: f64,
    pub rule_borrow_cosine_threshold: f64,
    pub default_trial_ttl: u32,
    pub inactive_retention_turns: u32,
    pub hysteresis_cooldown_evals: u64,
    pub min_probe_snr: f64,
    pub promote_gain_threshold: f64,
    pub min_settlements_for_promotion: u32,
}

impl Default for CalculusConfig {
    fn default() -> Self {
        Self {
            initial_radius: 0.45,
            min_radius: 0.18,
            max_radius: 0.75,
            low_dev_ratio: 0.35,
            stable_window: 3,
            max_ineffective_streak: 2,
            settlement_affinity_threshold: 0.55,
            rule_borrow_cosine_threshold: 0.25,
            default_trial_ttl: 3,
            inactive_retention_turns: 4,
            hysteresis_cooldown_evals: 2,
            min_probe_snr: 0.08,
            promote_gain_threshold: 0.12,
            min_settlements_for_promotion: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnchorRecord {
    pub anchor_id: String,
    pub settlement_key: String,
    pub origin_hint: String,
    pub goal_hint: String,
    pub allowed_prefixes: Vec<String>,
    pub origin_vec: Vec<f32>,
    pub goal_vec: Vec<f32>,
    pub last_state_vec: Vec<f32>,
    pub last_proj_s: f64,
    pub last_dev_norm: f64,
    pub radius_bound: f64,
    pub eval_seq: u64,
    pub stable_streak: u32,
    pub ineffective_streak: u32,
    pub config: CalculusConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnFacts {
    pub pod_id: String,
    pub summary: String,
    #[serde(default)]
    pub state_vec: Option<Vec<f32>>,
    #[serde(default)]
    pub external_outcome_accepted: Option<bool>,
    #[serde(default)]
    pub touched_paths: Vec<String>,
    #[serde(default)]
    pub executed_commands: Vec<String>,
    #[serde(default)]
    pub total_tool_calls: u32,
    #[serde(default)]
    pub failed_tool_calls: u32,
    #[serde(default)]
    pub repeated_edit_count: u32,
    #[serde(default)]
    pub checks_passed: u32,
    #[serde(default)]
    pub checks_failed: u32,
    #[serde(default)]
    pub prev_checks_passed: u32,
    #[serde(default)]
    pub active_tokens: u64,
    #[serde(default)]
    pub idle_tokens: u64,
    #[serde(default)]
    pub escaped_defect: bool,
    #[serde(default, alias = "execution_elapsed_ms")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, alias = "execution_budget_ms", alias = "duration_budget_ms")]
    pub budget_ms: Option<u64>,
    #[serde(default)]
    pub reworked_units: u32,
    #[serde(default)]
    pub total_units: u32,
    #[serde(default)]
    pub active_lanes: Option<u32>,
    #[serde(default)]
    pub productive_lane_limit: Option<u32>,
    #[serde(default)]
    pub coordination_overhead_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleChange {
    pub target_kind: String,
    pub item_id: String,
    pub op: LifecycleOp,
    pub from: LifecycleState,
    pub to: LifecycleState,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromotionProposal {
    pub proposal_id: String,
    pub rule_id: String,
    pub from_settlement: String,
    pub gain_ema: f64,
    pub positive_settlements: u32,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachinePredicateBinding {
    pub rule_id: String,
    pub predicate: ToolPredicate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodGovernanceBundle {
    pub anchor_id: String,
    pub settlement_key: String,
    pub pod_id: String,
    pub radius_bound: f64,
    pub active_rule_ids: Vec<String>,
    pub active_probe_ids: Vec<String>,
    pub prompt_envelope: String,
    pub machine_predicates: Vec<MachinePredicateBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub anchor_id: String,
    pub settlement_key: String,
    pub eval_seq: u64,
    pub step_effective: bool,
    pub probe_quality: f64,
    pub deviation_norm: f64,
    pub radius_bound: f64,
    pub regime: String,
    pub anomaly_triggered: bool,
    pub changes: Vec<LifecycleChange>,
    pub promotion_proposals: Vec<PromotionProposal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efficiency: Option<EfficiencyAssessment>,
}
