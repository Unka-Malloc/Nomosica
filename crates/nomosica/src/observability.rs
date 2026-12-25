//! Metera-facing, zero-dependency read-only evaluation snapshots.
//!
//! The snapshot is a deterministic projection over Nomosica's SQLite state: it
//! opens no network listener, mutates no governance state and depends on no
//! Metera, Prometheus or OpenTelemetry crate. Hosts may consume the typed JSON
//! document directly through `evaluation_snapshot`, or render the same snapshot
//! as bounded OpenMetrics text with [`EvaluationSnapshot::to_openmetrics`].

use crate::Result;
use crate::efficiency::TopologyAction;
use crate::model::{GovernanceScope, LifecycleState, ProbeKind};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const OBSERVATION_SCHEMA: &str = "nomosica.observation.v1";
pub const MAX_EXPORTED_SERIES: usize = 512;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologySignalCounts {
    pub aggregate: u64,
    pub disperse: u64,
    pub join: u64,
    pub split: u64,
}

impl TopologySignalCounts {
    pub fn total(self) -> u64 {
        self.aggregate
            .saturating_add(self.disperse)
            .saturating_add(self.join)
            .saturating_add(self.split)
    }

    pub fn increment(&mut self, action: TopologyAction, count: u64) {
        match action {
            TopologyAction::Aggregate => self.aggregate = self.aggregate.saturating_add(count),
            TopologyAction::Disperse => self.disperse = self.disperse.saturating_add(count),
            TopologyAction::Join => self.join = self.join.saturating_add(count),
            TopologyAction::Split => self.split = self.split.saturating_add(count),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LatestEvaluationSnapshot {
    pub eval_seq: u64,
    pub pod_id: String,
    pub step_effective: bool,
    pub probe_quality: f64,
    pub deviation_norm: f64,
    pub radius_bound: f64,
    pub regime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology_action: Option<TopologyAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_gain_score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorEvaluationSnapshot {
    pub anchor_id: String,
    pub settlement_key: String,
    pub eval_seq: u64,
    pub last_progress: f64,
    pub deviation_norm: f64,
    pub radius_bound: f64,
    pub deviation_pressure: f64,
    pub stable_streak: u32,
    pub ineffective_streak: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_evaluation: Option<LatestEvaluationSnapshot>,
    pub topology_signal_counts: TopologySignalCounts,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleGainSnapshot {
    pub rule_id: String,
    pub scope: GovernanceScope,
    pub state: LifecycleState,
    pub pinned: bool,
    pub gain_ema: f64,
    pub activations: u32,
    pub positive_settlements: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeSnrSnapshot {
    pub probe_id: String,
    pub scope: GovernanceScope,
    pub state: LifecycleState,
    pub pinned: bool,
    pub kind: ProbeKind,
    pub weight: f64,
    pub snr_score: f64,
    pub sample_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTotals {
    pub anchors: u64,
    pub evaluations: u64,
    pub rules: u64,
    pub probes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationSnapshot {
    pub schema: String,
    pub engine: String,
    pub version: String,
    pub anchors: Vec<AnchorEvaluationSnapshot>,
    pub rule_gains: Vec<RuleGainSnapshot>,
    pub probe_snrs: Vec<ProbeSnrSnapshot>,
    pub topology_signal_counts: TopologySignalCounts,
    pub totals: SnapshotTotals,
}

impl EvaluationSnapshot {
    /// Render the structured snapshot as deterministic OpenMetrics text without
    /// pulling in a metrics crate. Series are bounded; when the bound is hit,
    /// `nomosica_export_truncated` is set to 1 rather than silently pretending
    /// that a partial projection is complete.
    pub fn to_openmetrics(&self) -> String {
        let mut remaining = MAX_EXPORTED_SERIES;
        let mut truncated = false;
        let mut out = String::new();

        let mut deviation_samples = Vec::new();
        let mut pressure_samples = Vec::new();
        let mut radius_samples = Vec::new();
        let mut probe_quality_samples = Vec::new();
        let mut evaluation_gain_samples = Vec::new();
        let mut topology_samples = Vec::new();
        for anchor in &self.anchors {
            let labels = anchor_labels(&anchor.anchor_id, &anchor.settlement_key);
            deviation_samples.push(sample(&labels, anchor.deviation_norm));
            pressure_samples.push(sample(&labels, anchor.deviation_pressure));
            radius_samples.push(sample(&labels, anchor.radius_bound));
            if let Some(latest) = &anchor.latest_evaluation {
                let mut latest_labels = labels.clone();
                latest_labels.push(("pod_id".to_string(), latest.pod_id.clone()));
                probe_quality_samples.push(sample(&latest_labels, latest.probe_quality));
                if let Some(gain) = latest.rule_gain_score {
                    evaluation_gain_samples.push(sample(&latest_labels, gain));
                }
            }
            for (action, count) in [
                (
                    TopologyAction::Aggregate,
                    anchor.topology_signal_counts.aggregate,
                ),
                (
                    TopologyAction::Disperse,
                    anchor.topology_signal_counts.disperse,
                ),
                (TopologyAction::Join, anchor.topology_signal_counts.join),
                (TopologyAction::Split, anchor.topology_signal_counts.split),
            ] {
                let mut topology_labels = labels.clone();
                topology_labels.push(("signal".to_string(), action.as_str().to_string()));
                topology_samples.push(sample(&topology_labels, count));
            }
        }

        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_anchor_deviation_norm",
            "Latest normalized orthogonal deviation from the reference anchor corridor.",
            "gauge",
            deviation_samples,
        );
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_anchor_deviation_pressure",
            "Latest deviation normalized by the current corridor radius bound.",
            "gauge",
            pressure_samples,
        );
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_anchor_radius_bound",
            "Current corridor radius bound for the anchor.",
            "gauge",
            radius_samples,
        );
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_evaluation_probe_quality",
            "Probe quality recorded by the latest evaluation for an anchor and pod.",
            "gauge",
            probe_quality_samples,
        );
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_evaluation_rule_gain",
            "Pure efficiency rule-gain score recorded by the latest evaluation when timing facts were present.",
            "gauge",
            evaluation_gain_samples,
        );

        let rule_samples = self
            .rule_gains
            .iter()
            .map(|rule| {
                let labels = governance_labels(&rule.rule_id, &rule.scope, rule.state, rule.pinned);
                sample(&labels, rule.gain_ema)
            })
            .collect();
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_rule_gain",
            "Current exponentially weighted marginal gain of each non-deleted governed rule.",
            "gauge",
            rule_samples,
        );

        let probe_samples = self
            .probe_snrs
            .iter()
            .map(|probe| {
                let labels =
                    governance_labels(&probe.probe_id, &probe.scope, probe.state, probe.pinned);
                sample(&labels, probe.snr_score)
            })
            .collect();
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_probe_snr",
            "Current Welford signal-to-noise score of each non-deleted governed probe.",
            "gauge",
            probe_samples,
        );
        append_family(
            &mut out,
            &mut remaining,
            &mut truncated,
            "nomosica_topology_signals",
            "Persisted count of topology adjustment signals emitted by evaluations.",
            "counter",
            topology_samples,
        );

        out.push_str(
            "# HELP nomosica_export_truncated Whether series bounding truncated this exposition.\n",
        );
        out.push_str("# TYPE nomosica_export_truncated gauge\n");
        out.push_str(if truncated {
            "nomosica_export_truncated 1\n"
        } else {
            "nomosica_export_truncated 0\n"
        });
        out.push_str("# EOF\n");
        out
    }
}

pub fn evaluation_snapshot(store: &Store) -> Result<EvaluationSnapshot> {
    let anchors = store.list_anchors()?;
    let latest_rows = store.latest_evaluation_rows()?;
    let count_rows = store.topology_signal_count_rows()?;
    let rules = store.list_rules()?;
    let probes = store.list_probes()?;
    let evaluation_count = store.count_evaluations()?;

    let mut latest_by_anchor: BTreeMap<_, _> = latest_rows
        .into_iter()
        .map(|row| (row.anchor_id.clone(), row))
        .collect();
    let mut counts_by_anchor: BTreeMap<String, TopologySignalCounts> = BTreeMap::new();
    let mut total_counts = TopologySignalCounts::default();
    for row in count_rows {
        total_counts.increment(row.action, row.count);
        counts_by_anchor
            .entry(row.anchor_id)
            .or_default()
            .increment(row.action, row.count);
    }

    let anchor_snapshots = anchors
        .into_iter()
        .map(|anchor| {
            let latest =
                latest_by_anchor
                    .remove(&anchor.anchor_id)
                    .map(|row| LatestEvaluationSnapshot {
                        eval_seq: row.eval_seq,
                        pod_id: row.pod_id,
                        step_effective: row.step_effective,
                        probe_quality: row.probe_quality,
                        deviation_norm: row.deviation_norm,
                        radius_bound: row.radius_bound,
                        regime: row.regime,
                        topology_action: row.topology_action,
                        rule_gain_score: row.rule_gain_score,
                    });
            let topology_signal_counts = counts_by_anchor
                .remove(&anchor.anchor_id)
                .unwrap_or_default();
            AnchorEvaluationSnapshot {
                anchor_id: anchor.anchor_id,
                settlement_key: anchor.settlement_key,
                eval_seq: anchor.eval_seq,
                last_progress: anchor.last_proj_s,
                deviation_norm: anchor.last_dev_norm,
                radius_bound: anchor.radius_bound,
                deviation_pressure: finite_ratio(anchor.last_dev_norm, anchor.radius_bound),
                stable_streak: anchor.stable_streak,
                ineffective_streak: anchor.ineffective_streak,
                latest_evaluation: latest,
                topology_signal_counts,
            }
        })
        .collect::<Vec<_>>();

    let rule_gains = rules
        .into_iter()
        .map(|rule| RuleGainSnapshot {
            rule_id: rule.rule_id,
            scope: rule.scope,
            state: rule.state,
            pinned: rule.pinned,
            gain_ema: rule.gain_ema,
            activations: rule.activations,
            positive_settlements: rule.positive_settlements,
        })
        .collect::<Vec<_>>();
    let probe_snrs = probes
        .into_iter()
        .map(|probe| ProbeSnrSnapshot {
            probe_id: probe.probe_id,
            scope: probe.scope,
            state: probe.state,
            pinned: probe.pinned,
            kind: probe.kind,
            weight: probe.weight,
            snr_score: probe.snr_score,
            sample_count: probe.stats.count,
        })
        .collect::<Vec<_>>();

    Ok(EvaluationSnapshot {
        schema: OBSERVATION_SCHEMA.to_string(),
        engine: "nomosica".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        totals: SnapshotTotals {
            anchors: anchor_snapshots.len() as u64,
            evaluations: evaluation_count,
            rules: rule_gains.len() as u64,
            probes: probe_snrs.len() as u64,
        },
        anchors: anchor_snapshots,
        rule_gains,
        probe_snrs,
        topology_signal_counts: total_counts,
    })
}

fn finite_ratio(numerator: f64, denominator: f64) -> f64 {
    let value = numerator / denominator;
    if value.is_nan() {
        0.0
    } else if value == f64::INFINITY {
        f64::MAX
    } else if value == f64::NEG_INFINITY {
        -f64::MAX
    } else {
        value
    }
}

struct MetricSample {
    labels: Vec<(String, String)>,
    value: String,
}

fn sample(labels: &[(String, String)], value: impl std::fmt::Display) -> MetricSample {
    MetricSample {
        labels: labels.to_vec(),
        value: value.to_string(),
    }
}

fn anchor_labels(anchor_id: &str, settlement_key: &str) -> Vec<(String, String)> {
    vec![
        ("anchor_id".to_string(), anchor_id.to_string()),
        ("settlement_key".to_string(), settlement_key.to_string()),
    ]
}

fn governance_labels(
    item_id: &str,
    scope: &GovernanceScope,
    state: LifecycleState,
    pinned: bool,
) -> Vec<(String, String)> {
    let (scope_kind, scope_key) = scope.to_parts();
    vec![
        ("item_id".to_string(), item_id.to_string()),
        ("scope_kind".to_string(), scope_kind.to_string()),
        ("scope_key".to_string(), scope_key.to_string()),
        ("state".to_string(), state.as_str().to_string()),
        ("pinned".to_string(), pinned.to_string()),
    ]
}

fn append_family(
    out: &mut String,
    remaining: &mut usize,
    truncated: &mut bool,
    name: &str,
    help: &str,
    kind: &str,
    samples: Vec<MetricSample>,
) {
    let emit_count = samples.len().min(*remaining);
    if samples.len() > emit_count {
        *truncated = true;
    }
    if emit_count == 0 {
        if !samples.is_empty() {
            *truncated = true;
        }
        return;
    }
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
    let sample_name = if kind == "counter" {
        format!("{name}_total")
    } else {
        name.to_string()
    };
    for sample in samples.into_iter().take(emit_count) {
        let _ = writeln!(
            out,
            "{sample_name}{} {}",
            render_labels(&sample.labels),
            sample.value
        );
    }
    *remaining = remaining.saturating_sub(emit_count);
}

fn render_labels(labels: &[(String, String)]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let inner = labels
        .iter()
        .map(|(key, value)| format!("{key}=\"{}\"", escape_label(value)))
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{inner}}}")
}

fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}
