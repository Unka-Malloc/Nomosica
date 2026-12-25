use crate::vector::CorridorFrame;
use crate::{NomosicaError, Result};
use serde::{Deserialize, Serialize};

const MIN_ELAPSED_RATIO_FOR_RATE: f64 = 0.05;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalAnchorObservation {
    pub origin: Vec<f32>,
    pub goal: Vec<f32>,
    pub previous_state: Vec<f32>,
    pub current_state: Vec<f32>,
    #[serde(default = "default_deviation_budget")]
    pub deviation_budget: f64,
}

impl GoalAnchorObservation {
    pub fn measure(&self) -> Result<GoalMeasurement> {
        validate_finite_f32("origin", &self.origin)?;
        validate_finite_f32("goal", &self.goal)?;
        validate_finite_f32("previous_state", &self.previous_state)?;
        validate_finite_f32("current_state", &self.current_state)?;
        validate_finite_positive("deviation_budget", self.deviation_budget)?;

        let frame = CorridorFrame::new(self.origin.clone(), self.goal.clone())?;
        let previous = frame.project(&self.origin, &self.previous_state)?;
        let current = frame.project(&self.previous_state, &self.current_state)?;
        let progress_delta = current.raw_ratio - previous.raw_ratio;
        validate_finite_scalar("progress_delta", progress_delta)?;
        validate_finite_scalar("deviation_norm", current.deviation_norm)?;

        Ok(GoalMeasurement {
            previous_progress: previous.raw_ratio,
            current_progress: current.raw_ratio,
            progress_delta,
            deviation_norm: current.deviation_norm,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GoalMeasurement {
    pub previous_progress: f64,
    pub current_progress: f64,
    pub progress_delta: f64,
    pub deviation_norm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionTiming {
    pub elapsed_ms: u64,
    pub budget_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReworkFacts {
    pub reworked_units: u32,
    pub total_units: u32,
}

impl Default for ReworkFacts {
    fn default() -> Self {
        Self {
            reworked_units: 0,
            total_units: 1,
        }
    }
}

impl ReworkFacts {
    pub fn ratio(&self) -> f64 {
        if self.total_units == 0 {
            return if self.reworked_units == 0 { 0.0 } else { 1.0 };
        }
        ((self.reworked_units as f64) / (self.total_units as f64)).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FanoutFacts {
    pub active_lanes: u32,
    pub productive_lane_limit: u32,
    pub coordination_overhead_ratio: f64,
}

impl Default for FanoutFacts {
    fn default() -> Self {
        Self {
            active_lanes: 1,
            productive_lane_limit: 1,
            coordination_overhead_ratio: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TopologyThresholds {
    pub split_deviation_pressure: f64,
    pub split_rework_ratio: f64,
    pub join_fanout_pressure: f64,
    pub join_coordination_overhead: f64,
    pub stagnation_progress_delta: f64,
    pub stagnation_elapsed_ratio: f64,
    pub aggregate_progress_delta: f64,
    pub aggregate_probe_snr: f64,
}

impl Default for TopologyThresholds {
    fn default() -> Self {
        Self {
            split_deviation_pressure: 1.0,
            split_rework_ratio: 0.30,
            join_fanout_pressure: 1.25,
            join_coordination_overhead: 0.45,
            stagnation_progress_delta: 0.02,
            stagnation_elapsed_ratio: 0.50,
            aggregate_progress_delta: 0.05,
            aggregate_probe_snr: 0.40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyInput {
    pub anchor: GoalAnchorObservation,
    #[serde(default = "default_probe_snr")]
    pub probe_snr: f64,
    pub execution: ExecutionTiming,
    #[serde(default)]
    pub rework: ReworkFacts,
    #[serde(default)]
    pub fanout: FanoutFacts,
    #[serde(default)]
    pub thresholds: TopologyThresholds,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyMeasurements {
    pub progress_delta: f64,
    pub deviation_norm: f64,
    pub deviation_budget: f64,
    pub probe_snr: f64,
    pub execution: ExecutionTiming,
    pub rework: ReworkFacts,
    pub fanout: FanoutFacts,
    pub thresholds: TopologyThresholds,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyBreakdown {
    pub progress_delta: f64,
    pub progress_velocity: f64,
    pub elapsed_ratio: f64,
    pub deviation_norm: f64,
    pub deviation_pressure: f64,
    pub probe_confidence: f64,
    pub rework_ratio: f64,
    pub fanout_pressure: f64,
    pub coordination_overhead_ratio: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopologyAction {
    Aggregate,
    Disperse,
    Join,
    Split,
}

impl TopologyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aggregate => "aggregate",
            Self::Disperse => "disperse",
            Self::Join => "join",
            Self::Split => "split",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "aggregate" => Ok(Self::Aggregate),
            "disperse" => Ok(Self::Disperse),
            "join" => Ok(Self::Join),
            "split" => Ok(Self::Split),
            other => Err(NomosicaError::InvalidArgument(format!(
                "unknown topology action: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TopologyScores {
    pub aggregate: f64,
    pub disperse: f64,
    pub join: f64,
    pub split: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopologyDirective {
    pub action: TopologyAction,
    pub intensity: f64,
    pub scores: TopologyScores,
    pub rationale: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EfficiencyAssessment {
    pub rule_gain_score: f64,
    pub topology: TopologyDirective,
    pub breakdown: EfficiencyBreakdown,
}

pub fn evaluate_efficiency(input: &EfficiencyInput) -> Result<EfficiencyAssessment> {
    let goal = input.anchor.measure()?;
    let measurements = EfficiencyMeasurements {
        progress_delta: goal.progress_delta,
        deviation_norm: goal.deviation_norm,
        deviation_budget: input.anchor.deviation_budget,
        probe_snr: input.probe_snr,
        execution: input.execution,
        rework: input.rework,
        fanout: input.fanout,
        thresholds: input.thresholds,
    };
    evaluate_measurements(&measurements)
}

pub fn evaluate_measurements(
    measurements: &EfficiencyMeasurements,
) -> Result<EfficiencyAssessment> {
    validate_finite_scalar("progress_delta", measurements.progress_delta)?;
    validate_finite_scalar("deviation_norm", measurements.deviation_norm)?;
    validate_finite_positive("deviation_budget", measurements.deviation_budget)?;
    validate_finite_scalar("probe_snr", measurements.probe_snr)?;
    validate_finite_scalar(
        "coordination_overhead_ratio",
        measurements.fanout.coordination_overhead_ratio,
    )?;
    validate_thresholds(&measurements.thresholds)?;
    if measurements.execution.budget_ms == 0 {
        return Err(NomosicaError::InvalidArgument(
            "execution.budget_ms must be positive".into(),
        ));
    }
    if measurements.fanout.productive_lane_limit == 0 {
        return Err(NomosicaError::InvalidArgument(
            "fanout.productive_lane_limit must be positive".into(),
        ));
    }

    let elapsed_ratio = saturating_div(
        measurements.execution.elapsed_ms as f64,
        measurements.execution.budget_ms as f64,
    );
    let progress_velocity = saturating_div(
        measurements.progress_delta,
        elapsed_ratio.max(MIN_ELAPSED_RATIO_FOR_RATE),
    );
    let deviation_pressure = saturating_div(
        measurements.deviation_norm.max(0.0),
        measurements.deviation_budget,
    );
    let probe_confidence = measurements.probe_snr.clamp(0.0, 1.0);
    let rework_ratio = measurements.rework.ratio();
    let fanout_pressure = (measurements.fanout.active_lanes as f64)
        / (measurements.fanout.productive_lane_limit as f64);
    let coordination_overhead_ratio = measurements
        .fanout
        .coordination_overhead_ratio
        .clamp(0.0, 1.0);
    let thresholds = measurements.thresholds;

    let split_score = (0.75 * (deviation_pressure / thresholds.split_deviation_pressure)
        + 0.25 * (rework_ratio / thresholds.split_rework_ratio))
        .clamp(0.0, 1.0);

    let fanout_overload = if thresholds.join_fanout_pressure > 1.0 {
        ((fanout_pressure - 1.0) / (thresholds.join_fanout_pressure - 1.0)).clamp(0.0, 1.0)
    } else {
        (fanout_pressure >= thresholds.join_fanout_pressure) as u8 as f64
    };
    let overhead_overload =
        (coordination_overhead_ratio / thresholds.join_coordination_overhead).clamp(0.0, 1.0);
    let join_score = fanout_overload.max(overhead_overload);

    let stagnation_progress_evidence = if measurements.progress_delta <= 0.0 {
        1.0
    } else if measurements.progress_delta >= thresholds.stagnation_progress_delta {
        0.0
    } else {
        1.0 - (measurements.progress_delta / thresholds.stagnation_progress_delta)
    };
    let stagnation_time_evidence =
        (elapsed_ratio / thresholds.stagnation_elapsed_ratio).clamp(0.0, 1.0);
    let disperse_score = (stagnation_progress_evidence * stagnation_time_evidence).clamp(0.0, 1.0);

    let progress_evidence =
        (measurements.progress_delta / thresholds.aggregate_progress_delta).clamp(0.0, 1.0);
    let low_deviation_evidence = 1.0 - deviation_pressure.clamp(0.0, 1.0);
    let low_rework_evidence = 1.0 - rework_ratio;
    let aggregate_score =
        (progress_evidence * low_deviation_evidence * low_rework_evidence * probe_confidence)
            .clamp(0.0, 1.0);

    let scores = TopologyScores {
        aggregate: aggregate_score,
        disperse: disperse_score,
        join: join_score,
        split: split_score,
    };

    let split_signalled = deviation_pressure >= thresholds.split_deviation_pressure
        || rework_ratio >= thresholds.split_rework_ratio;
    let join_signalled = fanout_pressure >= thresholds.join_fanout_pressure
        || coordination_overhead_ratio >= thresholds.join_coordination_overhead;
    let disperse_signalled = measurements.progress_delta <= thresholds.stagnation_progress_delta
        && elapsed_ratio >= thresholds.stagnation_elapsed_ratio;
    let aggregate_signalled = measurements.progress_delta >= thresholds.aggregate_progress_delta
        && probe_confidence >= thresholds.aggregate_probe_snr
        && deviation_pressure < thresholds.split_deviation_pressure
        && rework_ratio < thresholds.split_rework_ratio;

    let mut rationale = Vec::new();
    let action = if split_signalled {
        if deviation_pressure >= thresholds.split_deviation_pressure {
            rationale.push("goal_deviation_exceeds_anchor_budget".to_string());
        }
        if rework_ratio >= thresholds.split_rework_ratio {
            rationale.push("rework_ratio_exceeds_split_threshold".to_string());
        }
        TopologyAction::Split
    } else if join_signalled {
        if fanout_pressure >= thresholds.join_fanout_pressure {
            rationale.push("fanout_pressure_exceeds_productive_limit".to_string());
        }
        if coordination_overhead_ratio >= thresholds.join_coordination_overhead {
            rationale.push("coordination_overhead_exceeds_join_threshold".to_string());
        }
        TopologyAction::Join
    } else if disperse_signalled {
        rationale.push("elapsed_time_consumed_without_anchor_progress".to_string());
        TopologyAction::Disperse
    } else if aggregate_signalled {
        rationale.push("low_noise_convergence_can_consolidate".to_string());
        TopologyAction::Aggregate
    } else {
        rationale.push("neutral_evidence_defaults_to_zero_intensity_consolidation".to_string());
        TopologyAction::Aggregate
    };

    let signalled = split_signalled || join_signalled || disperse_signalled || aggregate_signalled;
    let intensity = if !signalled {
        0.0
    } else {
        match action {
            TopologyAction::Split => split_score,
            TopologyAction::Join => join_score,
            TopologyAction::Disperse => disperse_score,
            TopologyAction::Aggregate => aggregate_score,
        }
        .clamp(0.0, 1.0)
    };

    let time_overrun = (elapsed_ratio - 1.0).clamp(0.0, 2.0);
    let fanout_excess = (fanout_pressure - 1.0).clamp(0.0, 2.0);
    let raw_gain = saturate_nonfinite(
        progress_velocity
            - 0.75 * deviation_pressure.min(2.0)
            - 0.50 * rework_ratio
            - 0.35 * time_overrun
            - 0.20 * fanout_excess,
    );
    let unit_gain = raw_gain / (1.0 + raw_gain.abs());
    let rule_gain_score = (unit_gain * probe_confidence).clamp(-1.0, 1.0);

    let assessment = EfficiencyAssessment {
        rule_gain_score,
        topology: TopologyDirective {
            action,
            intensity,
            scores,
            rationale,
        },
        breakdown: EfficiencyBreakdown {
            progress_delta: measurements.progress_delta,
            progress_velocity,
            elapsed_ratio,
            deviation_norm: measurements.deviation_norm,
            deviation_pressure,
            probe_confidence,
            rework_ratio,
            fanout_pressure,
            coordination_overhead_ratio,
        },
    };
    validate_assessment_finite(&assessment)?;
    Ok(assessment)
}

fn default_deviation_budget() -> f64 {
    0.20
}

fn default_probe_snr() -> f64 {
    0.50
}

fn saturating_div(numerator: f64, denominator: f64) -> f64 {
    saturate_nonfinite(numerator / denominator)
}

fn saturate_nonfinite(value: f64) -> f64 {
    if value == f64::INFINITY {
        f64::MAX
    } else if value == f64::NEG_INFINITY {
        -f64::MAX
    } else {
        value
    }
}

fn validate_assessment_finite(assessment: &EfficiencyAssessment) -> Result<()> {
    validate_finite_scalar("rule_gain_score", assessment.rule_gain_score)?;
    validate_finite_scalar("topology.intensity", assessment.topology.intensity)?;
    validate_finite_scalar(
        "topology.scores.aggregate",
        assessment.topology.scores.aggregate,
    )?;
    validate_finite_scalar(
        "topology.scores.disperse",
        assessment.topology.scores.disperse,
    )?;
    validate_finite_scalar("topology.scores.join", assessment.topology.scores.join)?;
    validate_finite_scalar("topology.scores.split", assessment.topology.scores.split)?;
    validate_finite_scalar(
        "breakdown.progress_delta",
        assessment.breakdown.progress_delta,
    )?;
    validate_finite_scalar(
        "breakdown.progress_velocity",
        assessment.breakdown.progress_velocity,
    )?;
    validate_finite_scalar(
        "breakdown.elapsed_ratio",
        assessment.breakdown.elapsed_ratio,
    )?;
    validate_finite_scalar(
        "breakdown.deviation_norm",
        assessment.breakdown.deviation_norm,
    )?;
    validate_finite_scalar(
        "breakdown.deviation_pressure",
        assessment.breakdown.deviation_pressure,
    )?;
    validate_finite_scalar(
        "breakdown.probe_confidence",
        assessment.breakdown.probe_confidence,
    )?;
    validate_finite_scalar("breakdown.rework_ratio", assessment.breakdown.rework_ratio)?;
    validate_finite_scalar(
        "breakdown.fanout_pressure",
        assessment.breakdown.fanout_pressure,
    )?;
    validate_finite_scalar(
        "breakdown.coordination_overhead_ratio",
        assessment.breakdown.coordination_overhead_ratio,
    )
}

fn validate_thresholds(thresholds: &TopologyThresholds) -> Result<()> {
    validate_finite_positive(
        "thresholds.split_deviation_pressure",
        thresholds.split_deviation_pressure,
    )?;
    validate_finite_positive(
        "thresholds.split_rework_ratio",
        thresholds.split_rework_ratio,
    )?;
    validate_finite_positive(
        "thresholds.join_fanout_pressure",
        thresholds.join_fanout_pressure,
    )?;
    validate_finite_positive(
        "thresholds.join_coordination_overhead",
        thresholds.join_coordination_overhead,
    )?;
    validate_finite_positive(
        "thresholds.stagnation_progress_delta",
        thresholds.stagnation_progress_delta,
    )?;
    validate_finite_positive(
        "thresholds.stagnation_elapsed_ratio",
        thresholds.stagnation_elapsed_ratio,
    )?;
    validate_finite_positive(
        "thresholds.aggregate_progress_delta",
        thresholds.aggregate_progress_delta,
    )?;
    validate_finite_positive(
        "thresholds.aggregate_probe_snr",
        thresholds.aggregate_probe_snr,
    )
}

fn validate_finite_f32(name: &str, values: &[f32]) -> Result<()> {
    if values.iter().any(|v| !v.is_finite()) {
        return Err(NomosicaError::InvalidArgument(format!(
            "{name} must contain only finite values"
        )));
    }
    Ok(())
}

fn validate_finite_positive(name: &str, value: f64) -> Result<()> {
    validate_finite_scalar(name, value)?;
    if value <= 0.0 {
        return Err(NomosicaError::InvalidArgument(format!(
            "{name} must be positive"
        )));
    }
    Ok(())
}

fn validate_finite_scalar(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() {
        return Err(NomosicaError::InvalidArgument(format!(
            "{name} must be finite"
        )));
    }
    Ok(())
}
