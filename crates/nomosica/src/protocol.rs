use crate::NomosicaError;
use crate::efficiency::{EfficiencyInput, evaluate_efficiency};
use crate::model::{GovernedRule, LifecycleOp, TurnFacts};
use crate::observability::OBSERVATION_SCHEMA;
use crate::regulator::{BindAnchorRequest, Governor};
use crate::synthesizer::HeuristicSynthesizer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PROTOCOL: &str = "nomosica.runtime.v1";

#[derive(Debug, Deserialize)]
pub struct RequestEnvelope {
    pub protocol: String,
    pub id: u64,
    pub op: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Serialize)]
pub struct ResponseEnvelope {
    pub protocol: &'static str,
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub reason: String,
}

#[derive(Deserialize)]
struct BundleArgs {
    anchor_id: String,
    pod_id: String,
}

#[derive(Deserialize)]
struct EvaluateArgs {
    anchor_id: String,
    facts: TurnFacts,
}

#[derive(Deserialize)]
struct AnchorIdArgs {
    anchor_id: String,
}

#[derive(Deserialize)]
struct LifecycleArgs {
    item_id: String,
    op: LifecycleOp,
}

#[derive(Deserialize)]
struct ConfirmPromotionArgs {
    proposal_id: String,
    #[serde(default)]
    pin_floor: bool,
}

#[derive(Deserialize)]
struct ListPromotionsArgs {
    #[serde(default)]
    status: Option<String>,
}

pub fn handle_line(gov: &mut Governor, line: &str) -> ResponseEnvelope {
    let parsed: std::result::Result<RequestEnvelope, _> = serde_json::from_str(line);
    let req = match parsed {
        Ok(r) => r,
        Err(e) => {
            return err_env(0, "invalid_request", e.to_string());
        }
    };
    if req.protocol != PROTOCOL {
        return err_env(
            req.id,
            "protocol_mismatch",
            format!("expected {PROTOCOL}, got {}", req.protocol),
        );
    }
    match dispatch_op(gov, &req.op, req.payload) {
        Ok(val) => ResponseEnvelope {
            protocol: PROTOCOL,
            id: req.id,
            ok: true,
            result: Some(val),
            error: None,
        },
        Err(err) => {
            let (code, reason) = map_err(&err);
            err_env(req.id, code, reason)
        }
    }
}

fn dispatch_op(gov: &mut Governor, op: &str, payload: Value) -> crate::Result<Value> {
    let synth = HeuristicSynthesizer;
    match op {
        "describe" => Ok(json!({
            "protocol": PROTOCOL,
            "engine": "nomosica",
            "role": "rule_and_probe_calculus",
            "version": env!("CARGO_PKG_VERSION"),
            "observation_schema": OBSERVATION_SCHEMA,
        })),
        "seed_defaults" => {
            gov.seed_defaults()?;
            Ok(json!({ "seeded": true }))
        }
        "bind_anchor" => {
            let args: BindAnchorRequest = serde_json::from_value(payload)?;
            let rec = gov.bind_anchor(args)?;
            Ok(serde_json::to_value(rec)?)
        }
        "compile_bundle" => {
            let args: BundleArgs = serde_json::from_value(payload)?;
            let bundle = gov.compile_bundle(&args.anchor_id, &args.pod_id)?;
            Ok(serde_json::to_value(bundle)?)
        }
        "evaluate_turn" => {
            let args: EvaluateArgs = serde_json::from_value(payload)?;
            let report = gov.evaluate_turn(&args.anchor_id, args.facts, &synth)?;
            Ok(serde_json::to_value(report)?)
        }
        "evaluate_efficiency" => {
            let input: EfficiencyInput = serde_json::from_value(payload)?;
            let report = evaluate_efficiency(&input)?;
            Ok(serde_json::to_value(report)?)
        }
        "evaluation_snapshot" | "observation_snapshot" => {
            let snapshot = gov.evaluation_snapshot()?;
            Ok(serde_json::to_value(snapshot)?)
        }
        "get_anchor" => {
            let args: AnchorIdArgs = serde_json::from_value(payload)?;
            let rec = gov.store.get_anchor(&args.anchor_id)?;
            Ok(serde_json::to_value(rec)?)
        }
        "add_rule" => {
            let rule: GovernedRule = serde_json::from_value(payload)?;
            let out = gov.add_rule(rule)?;
            Ok(serde_json::to_value(out)?)
        }
        "apply_rule_op" => {
            let args: LifecycleArgs = serde_json::from_value(payload)?;
            let out = gov.apply_rule_op(&args.item_id, args.op)?;
            Ok(serde_json::to_value(out)?)
        }
        "apply_probe_op" => {
            let args: LifecycleArgs = serde_json::from_value(payload)?;
            let out = gov.apply_probe_op(&args.item_id, args.op)?;
            Ok(serde_json::to_value(out)?)
        }
        "list_promotions" => {
            let args: ListPromotionsArgs = serde_json::from_value(payload)?;
            let out = gov.store.list_promotions(args.status.as_deref())?;
            Ok(serde_json::to_value(out)?)
        }
        "confirm_promotion" => {
            let args: ConfirmPromotionArgs = serde_json::from_value(payload)?;
            let out = gov.confirm_promotion(&args.proposal_id, args.pin_floor)?;
            Ok(serde_json::to_value(out)?)
        }
        other => Err(NomosicaError::InvalidArgument(format!(
            "unsupported_operation: {other}"
        ))),
    }
}

fn map_err(err: &NomosicaError) -> (&'static str, String) {
    match err {
        NomosicaError::PinnedImmutable(_) => ("pinned_immutable", err.to_string()),
        NomosicaError::InvalidTransition { .. } => ("invalid_transition", err.to_string()),
        NomosicaError::DimensionMismatch { .. } => ("dimension_mismatch", err.to_string()),
        NomosicaError::NotFound(_) => ("not_found", err.to_string()),
        NomosicaError::InvalidArgument(msg) if msg.starts_with("unsupported_operation:") => {
            ("unsupported_operation", msg.clone())
        }
        NomosicaError::InvalidArgument(_) => ("invalid_argument", err.to_string()),
        NomosicaError::Storage(_) => ("storage_error", err.to_string()),
        NomosicaError::Serialization(_) => ("invalid_payload", err.to_string()),
    }
}

fn err_env(id: u64, code: &str, reason: String) -> ResponseEnvelope {
    ResponseEnvelope {
        protocol: PROTOCOL,
        id,
        ok: false,
        result: None,
        error: Some(ErrorBody {
            code: code.into(),
            reason,
        }),
    }
}
