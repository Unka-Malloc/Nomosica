use crate::efficiency::TopologyAction;
use crate::model::{
    AnchorRecord, CalculusConfig, GovernanceScope, GovernedProbe, GovernedRule, LifecycleState,
    ProbeKind, PromotionProposal, ToolPredicate, TurnFacts, WelfordStats,
};
use crate::vector::{decode_f32_le, encode_f32_le};
use crate::{NomosicaError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::path::Path;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS nomosica_anchors (
    anchor_id TEXT PRIMARY KEY,
    settlement_key TEXT NOT NULL,
    origin_hint TEXT NOT NULL,
    goal_hint TEXT NOT NULL,
    allowed_prefixes_json TEXT NOT NULL,
    origin_vec BLOB NOT NULL,
    goal_vec BLOB NOT NULL,
    last_state_vec BLOB NOT NULL,
    last_proj_s REAL NOT NULL,
    last_dev_norm REAL NOT NULL,
    radius_bound REAL NOT NULL,
    eval_seq INTEGER NOT NULL,
    stable_streak INTEGER NOT NULL,
    ineffective_streak INTEGER NOT NULL,
    config_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_nomosica_anchors_settlement
    ON nomosica_anchors (settlement_key);

CREATE TABLE IF NOT EXISTS nomosica_evaluations (
    anchor_id TEXT NOT NULL,
    eval_seq INTEGER NOT NULL,
    pod_id TEXT NOT NULL,
    state_vec BLOB NOT NULL,
    step_effective INTEGER NOT NULL,
    probe_quality REAL NOT NULL,
    dev_norm REAL NOT NULL,
    radius_bound REAL NOT NULL,
    regime TEXT NOT NULL,
    topology_action TEXT,
    rule_gain_score REAL,
    raw_facts_json TEXT NOT NULL,
    PRIMARY KEY (anchor_id, eval_seq),
    FOREIGN KEY (anchor_id) REFERENCES nomosica_anchors(anchor_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS nomosica_rules (
    rule_id TEXT PRIMARY KEY,
    scope_kind TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    pinned INTEGER NOT NULL,
    state TEXT NOT NULL,
    machine_predicate_json TEXT,
    prompt_clause TEXT NOT NULL,
    target_vec BLOB NOT NULL,
    gain_ema REAL NOT NULL,
    activations INTEGER NOT NULL,
    positive_settlements INTEGER NOT NULL,
    ttl_turns INTEGER,
    inactive_turns INTEGER NOT NULL,
    cooldown_until_eval INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_nomosica_rules_scope_state
    ON nomosica_rules (scope_kind, scope_key, state);

CREATE TABLE IF NOT EXISTS nomosica_probes (
    probe_id TEXT PRIMARY KEY,
    scope_kind TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    pinned INTEGER NOT NULL,
    state TEXT NOT NULL,
    probe_kind_json TEXT NOT NULL,
    weight REAL NOT NULL,
    stats_json TEXT NOT NULL,
    snr_score REAL NOT NULL,
    ttl_turns INTEGER,
    inactive_turns INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_nomosica_probes_scope_state
    ON nomosica_probes (scope_kind, scope_key, state);

CREATE TABLE IF NOT EXISTS nomosica_promotions (
    proposal_id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL UNIQUE,
    from_settlement TEXT NOT NULL,
    gain_ema REAL NOT NULL,
    positive_settlements INTEGER NOT NULL,
    status TEXT NOT NULL
);
"#;

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(columns)
}

fn migrate_rule_predicate_column(conn: &Connection) -> Result<()> {
    let columns = table_columns(conn, "nomosica_rules")?;
    let has_legacy = columns.iter().any(|c| c == "ahe_predicate_json");
    let has_current = columns.iter().any(|c| c == "machine_predicate_json");
    if has_legacy && !has_current {
        conn.execute(
            "ALTER TABLE nomosica_rules
             RENAME COLUMN ahe_predicate_json TO machine_predicate_json",
            [],
        )?;
    }
    Ok(())
}

fn migrate_evaluation_metric_columns(conn: &Connection) -> Result<()> {
    let columns = table_columns(conn, "nomosica_evaluations")?;
    if !columns.iter().any(|c| c == "topology_action") {
        conn.execute(
            "ALTER TABLE nomosica_evaluations
             ADD COLUMN topology_action TEXT",
            [],
        )?;
    }
    if !columns.iter().any(|c| c == "rule_gain_score") {
        conn.execute(
            "ALTER TABLE nomosica_evaluations
             ADD COLUMN rule_gain_score REAL",
            [],
        )?;
    }
    Ok(())
}

pub struct AnchorHead {
    pub settlement_key: String,
    pub origin_vec: Vec<f32>,
    pub goal_vec: Vec<f32>,
}

pub(crate) struct EvalWrite<'a> {
    pub anchor_id: &'a str,
    pub eval_seq: u64,
    pub facts: &'a TurnFacts,
    pub state_vec: &'a [f32],
    pub step_effective: bool,
    pub probe_quality: f64,
    pub dev_norm: f64,
    pub radius_bound: f64,
    pub regime: &'a str,
    pub topology_action: Option<TopologyAction>,
    pub rule_gain_score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EvaluationMetricRow {
    pub anchor_id: String,
    pub eval_seq: u64,
    pub pod_id: String,
    pub step_effective: bool,
    pub probe_quality: f64,
    pub deviation_norm: f64,
    pub radius_bound: f64,
    pub regime: String,
    pub topology_action: Option<TopologyAction>,
    pub rule_gain_score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologySignalCountRow {
    pub anchor_id: String,
    pub action: TopologyAction,
    pub count: u64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.execute_batch(SCHEMA_SQL)?;
        migrate_rule_predicate_column(&conn)?;
        migrate_evaluation_metric_columns(&conn)?;
        Ok(Self { conn })
    }

    pub fn with_immediate_tx<T>(
        &mut self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn list_settlement_heads(&self) -> Result<Vec<AnchorHead>> {
        let mut stmt = self.conn.prepare(
            "SELECT settlement_key, origin_vec, goal_vec
             FROM nomosica_anchors
             GROUP BY settlement_key",
        )?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let o_blob: Vec<u8> = row.get(1)?;
            let g_blob: Vec<u8> = row.get(2)?;
            Ok((key, o_blob, g_blob))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (settlement_key, ob, gb) = item?;
            out.push(AnchorHead {
                settlement_key,
                origin_vec: decode_f32_le(&ob)?,
                goal_vec: decode_f32_le(&gb)?,
            });
        }
        Ok(out)
    }

    pub fn get_anchor(&self, anchor_id: &str) -> Result<AnchorRecord> {
        read_anchor(&self.conn, anchor_id)?
            .ok_or_else(|| NomosicaError::NotFound(format!("anchor {anchor_id}")))
    }

    pub fn list_anchors(&self) -> Result<Vec<AnchorRecord>> {
        read_anchors(&self.conn)
    }

    pub fn list_rules(&self) -> Result<Vec<GovernedRule>> {
        read_all_rules(&self.conn)
    }

    pub fn list_probes(&self) -> Result<Vec<GovernedProbe>> {
        read_all_probes(&self.conn)
    }

    pub fn latest_evaluation_rows(&self) -> Result<Vec<EvaluationMetricRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.anchor_id, e.eval_seq, e.pod_id, e.step_effective, e.probe_quality,
                    e.dev_norm, e.radius_bound, e.regime, e.topology_action, e.rule_gain_score
             FROM nomosica_evaluations e
             INNER JOIN (
                 SELECT anchor_id, MAX(eval_seq) AS max_seq
                 FROM nomosica_evaluations
                 GROUP BY anchor_id
             ) latest ON latest.anchor_id = e.anchor_id AND latest.max_seq = e.eval_seq
             ORDER BY e.anchor_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i32>(3)? != 0,
                row.get::<_, f64>(4)?,
                row.get::<_, f64>(5)?,
                row.get::<_, f64>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<f64>>(9)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let r = item?;
            out.push(EvaluationMetricRow {
                anchor_id: r.0,
                eval_seq: r.1,
                pod_id: r.2,
                step_effective: r.3,
                probe_quality: r.4,
                deviation_norm: r.5,
                radius_bound: r.6,
                regime: r.7,
                topology_action: match r.8 {
                    Some(action) => Some(TopologyAction::parse(&action)?),
                    None => None,
                },
                rule_gain_score: r.9,
            });
        }
        Ok(out)
    }

    pub fn topology_signal_count_rows(&self) -> Result<Vec<TopologySignalCountRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT anchor_id, topology_action, COUNT(*)
             FROM nomosica_evaluations
             WHERE topology_action IS NOT NULL
             GROUP BY anchor_id, topology_action
             ORDER BY anchor_id ASC, topology_action ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (anchor_id, action, count) = item?;
            out.push(TopologySignalCountRow {
                anchor_id,
                action: TopologyAction::parse(&action)?,
                count,
            });
        }
        Ok(out)
    }

    pub fn count_evaluations(&self) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM nomosica_evaluations", [], |row| {
                row.get::<_, u64>(0)
            })?)
    }

    pub fn list_visible_rules(
        &self,
        settlement_key: &str,
        pod_id: &str,
    ) -> Result<Vec<GovernedRule>> {
        read_visible_rules(&self.conn, settlement_key, pod_id)
    }

    pub fn list_visible_probes(
        &self,
        settlement_key: &str,
        pod_id: &str,
    ) -> Result<Vec<GovernedProbe>> {
        read_visible_probes(&self.conn, settlement_key, pod_id)
    }

    pub fn get_rule(&self, rule_id: &str) -> Result<GovernedRule> {
        read_rule(&self.conn, rule_id)?
            .ok_or_else(|| NomosicaError::NotFound(format!("rule {rule_id}")))
    }

    pub fn get_probe(&self, probe_id: &str) -> Result<GovernedProbe> {
        read_probe(&self.conn, probe_id)?
            .ok_or_else(|| NomosicaError::NotFound(format!("probe {probe_id}")))
    }

    pub fn list_promotions(&self, status_filter: Option<&str>) -> Result<Vec<PromotionProposal>> {
        let sql = if status_filter.is_some() {
            "SELECT proposal_id, rule_id, from_settlement, gain_ema, positive_settlements, status
             FROM nomosica_promotions WHERE status = ?1 ORDER BY gain_ema DESC"
        } else {
            "SELECT proposal_id, rule_id, from_settlement, gain_ema, positive_settlements, status
             FROM nomosica_promotions ORDER BY gain_ema DESC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mapper = |row: &rusqlite::Row<'_>| {
            Ok(PromotionProposal {
                proposal_id: row.get(0)?,
                rule_id: row.get(1)?,
                from_settlement: row.get(2)?,
                gain_ema: row.get(3)?,
                positive_settlements: row.get(4)?,
                status: row.get(5)?,
            })
        };
        let mut out = Vec::new();
        if let Some(st) = status_filter {
            for r in stmt.query_map(params![st], mapper)? {
                out.push(r?);
            }
        } else {
            for r in stmt.query_map([], mapper)? {
                out.push(r?);
            }
        }
        Ok(out)
    }
}

pub(crate) fn upsert_anchor(tx: &Transaction<'_>, rec: &AnchorRecord) -> Result<()> {
    let prefixes_json = serde_json::to_string(&rec.allowed_prefixes)?;
    let cfg_json = serde_json::to_string(&rec.config)?;
    tx.execute(
        "INSERT INTO nomosica_anchors (
            anchor_id, settlement_key, origin_hint, goal_hint,
            allowed_prefixes_json, origin_vec, goal_vec, last_state_vec,
            last_proj_s, last_dev_norm, radius_bound, eval_seq, stable_streak, ineffective_streak, config_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(anchor_id) DO UPDATE SET
            settlement_key = excluded.settlement_key,
            origin_hint = excluded.origin_hint,
            goal_hint = excluded.goal_hint,
            allowed_prefixes_json = excluded.allowed_prefixes_json,
            origin_vec = excluded.origin_vec,
            goal_vec = excluded.goal_vec,
            last_state_vec = excluded.last_state_vec,
            last_proj_s = excluded.last_proj_s,
            last_dev_norm = excluded.last_dev_norm,
            radius_bound = excluded.radius_bound,
            eval_seq = excluded.eval_seq,
            stable_streak = excluded.stable_streak,
            ineffective_streak = excluded.ineffective_streak,
            config_json = excluded.config_json",
        params![
            rec.anchor_id,
            rec.settlement_key,
            rec.origin_hint,
            rec.goal_hint,
            prefixes_json,
            encode_f32_le(&rec.origin_vec),
            encode_f32_le(&rec.goal_vec),
            encode_f32_le(&rec.last_state_vec),
            rec.last_proj_s,
            rec.last_dev_norm,
            rec.radius_bound,
            rec.eval_seq,
            rec.stable_streak,
            rec.ineffective_streak,
            cfg_json,
        ],
    )?;
    Ok(())
}

pub(crate) fn insert_evaluation(tx: &Transaction<'_>, ev: &EvalWrite<'_>) -> Result<()> {
    let raw_json = serde_json::to_string(ev.facts)?;
    tx.execute(
        "INSERT INTO nomosica_evaluations (
            anchor_id, eval_seq, pod_id, state_vec, step_effective,
            probe_quality, dev_norm, radius_bound, regime, topology_action, rule_gain_score, raw_facts_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            ev.anchor_id,
            ev.eval_seq,
            ev.facts.pod_id,
            encode_f32_le(ev.state_vec),
            i32::from(ev.step_effective),
            ev.probe_quality,
            ev.dev_norm,
            ev.radius_bound,
            ev.regime,
            ev.topology_action.map(|action| action.as_str()),
            ev.rule_gain_score,
            raw_json,
        ],
    )?;
    Ok(())
}

pub(crate) fn upsert_rule(tx: &Transaction<'_>, rule: &GovernedRule) -> Result<()> {
    let (sk, skey) = rule.scope.to_parts();
    let pred_json = match &rule.machine_predicate {
        Some(p) => Some(serde_json::to_string(p)?),
        None => None,
    };
    tx.execute(
        "INSERT INTO nomosica_rules (
            rule_id, scope_kind, scope_key, pinned, state, machine_predicate_json,
            prompt_clause, target_vec, gain_ema, activations, positive_settlements,
            ttl_turns, inactive_turns, cooldown_until_eval
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(rule_id) DO UPDATE SET
            scope_kind = excluded.scope_kind,
            scope_key = excluded.scope_key,
            pinned = excluded.pinned,
            state = excluded.state,
            machine_predicate_json = excluded.machine_predicate_json,
            prompt_clause = excluded.prompt_clause,
            target_vec = excluded.target_vec,
            gain_ema = excluded.gain_ema,
            activations = excluded.activations,
            positive_settlements = excluded.positive_settlements,
            ttl_turns = excluded.ttl_turns,
            inactive_turns = excluded.inactive_turns,
            cooldown_until_eval = excluded.cooldown_until_eval",
        params![
            rule.rule_id,
            sk,
            skey,
            i32::from(rule.pinned),
            rule.state.as_str(),
            pred_json,
            rule.prompt_clause,
            encode_f32_le(&rule.target_vec),
            rule.gain_ema,
            rule.activations,
            rule.positive_settlements,
            rule.ttl_turns,
            rule.inactive_turns,
            rule.cooldown_until_eval,
        ],
    )?;
    Ok(())
}

pub(crate) fn upsert_probe(tx: &Transaction<'_>, probe: &GovernedProbe) -> Result<()> {
    let (sk, skey) = probe.scope.to_parts();
    let kind_json = serde_json::to_string(&probe.kind)?;
    let stats_json = serde_json::to_string(&probe.stats)?;
    tx.execute(
        "INSERT INTO nomosica_probes (
            probe_id, scope_kind, scope_key, pinned, state, probe_kind_json,
            weight, stats_json, snr_score, ttl_turns, inactive_turns
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(probe_id) DO UPDATE SET
            scope_kind = excluded.scope_kind,
            scope_key = excluded.scope_key,
            pinned = excluded.pinned,
            state = excluded.state,
            probe_kind_json = excluded.probe_kind_json,
            weight = excluded.weight,
            stats_json = excluded.stats_json,
            snr_score = excluded.snr_score,
            ttl_turns = excluded.ttl_turns,
            inactive_turns = excluded.inactive_turns",
        params![
            probe.probe_id,
            sk,
            skey,
            i32::from(probe.pinned),
            probe.state.as_str(),
            kind_json,
            probe.weight,
            stats_json,
            probe.snr_score,
            probe.ttl_turns,
            probe.inactive_turns,
        ],
    )?;
    Ok(())
}

pub(crate) fn upsert_promotion(tx: &Transaction<'_>, p: &PromotionProposal) -> Result<()> {
    tx.execute(
        "INSERT INTO nomosica_promotions (
            proposal_id, rule_id, from_settlement, gain_ema, positive_settlements, status
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(rule_id) DO UPDATE SET
            gain_ema = excluded.gain_ema,
            positive_settlements = excluded.positive_settlements",
        params![
            p.proposal_id,
            p.rule_id,
            p.from_settlement,
            p.gain_ema,
            p.positive_settlements,
            p.status,
        ],
    )?;
    Ok(())
}

pub(crate) fn get_promotion_tx(
    tx: &Transaction<'_>,
    proposal_id: &str,
) -> Result<Option<PromotionProposal>> {
    tx.query_row(
        "SELECT proposal_id, rule_id, from_settlement, gain_ema, positive_settlements, status
         FROM nomosica_promotions WHERE proposal_id = ?1",
        params![proposal_id],
        |row| {
            Ok(PromotionProposal {
                proposal_id: row.get(0)?,
                rule_id: row.get(1)?,
                from_settlement: row.get(2)?,
                gain_ema: row.get(3)?,
                positive_settlements: row.get(4)?,
                status: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

pub(crate) fn mark_promotion_status_tx(
    tx: &Transaction<'_>,
    proposal_id: &str,
    status: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE nomosica_promotions SET status = ?2 WHERE proposal_id = ?1",
        params![proposal_id, status],
    )?;
    Ok(())
}

pub(crate) fn read_anchors(conn: &Connection) -> Result<Vec<AnchorRecord>> {
    let mut stmt = conn.prepare(
        "SELECT anchor_id, settlement_key, origin_hint, goal_hint,
                allowed_prefixes_json, origin_vec, goal_vec, last_state_vec,
                last_proj_s, last_dev_norm, radius_bound, eval_seq, stable_streak, ineffective_streak, config_json
         FROM nomosica_anchors
         ORDER BY anchor_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Vec<u8>>(5)?,
            row.get::<_, Vec<u8>>(6)?,
            row.get::<_, Vec<u8>>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, f64>(9)?,
            row.get::<_, f64>(10)?,
            row.get::<_, u64>(11)?,
            row.get::<_, u32>(12)?,
            row.get::<_, u32>(13)?,
            row.get::<_, String>(14)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        let t = item?;
        let allowed_prefixes: Vec<String> = serde_json::from_str(&t.4)?;
        let config: CalculusConfig = serde_json::from_str(&t.14)?;
        out.push(AnchorRecord {
            anchor_id: t.0,
            settlement_key: t.1,
            origin_hint: t.2,
            goal_hint: t.3,
            allowed_prefixes,
            origin_vec: decode_f32_le(&t.5)?,
            goal_vec: decode_f32_le(&t.6)?,
            last_state_vec: decode_f32_le(&t.7)?,
            last_proj_s: t.8,
            last_dev_norm: t.9,
            radius_bound: t.10,
            eval_seq: t.11,
            stable_streak: t.12,
            ineffective_streak: t.13,
            config,
        });
    }
    Ok(out)
}

pub(crate) fn read_anchor(conn: &Connection, anchor_id: &str) -> Result<Option<AnchorRecord>> {
    let raw = conn
        .query_row(
            "SELECT anchor_id, settlement_key, origin_hint, goal_hint,
                    allowed_prefixes_json, origin_vec, goal_vec, last_state_vec,
                    last_proj_s, last_dev_norm, radius_bound, eval_seq, stable_streak, ineffective_streak, config_json
             FROM nomosica_anchors WHERE anchor_id = ?1",
            params![anchor_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Vec<u8>>(5)?,
                    row.get::<_, Vec<u8>>(6)?,
                    row.get::<_, Vec<u8>>(7)?,
                    row.get::<_, f64>(8)?,
                    row.get::<_, f64>(9)?,
                    row.get::<_, f64>(10)?,
                    row.get::<_, u64>(11)?,
                    row.get::<_, u32>(12)?,
                    row.get::<_, u32>(13)?,
                    row.get::<_, String>(14)?,
                ))
            },
        )
        .optional()?;
    let Some(t) = raw else {
        return Ok(None);
    };
    let allowed_prefixes: Vec<String> = serde_json::from_str(&t.4)?;
    let config: CalculusConfig = serde_json::from_str(&t.14)?;
    Ok(Some(AnchorRecord {
        anchor_id: t.0,
        settlement_key: t.1,
        origin_hint: t.2,
        goal_hint: t.3,
        allowed_prefixes,
        origin_vec: decode_f32_le(&t.5)?,
        goal_vec: decode_f32_le(&t.6)?,
        last_state_vec: decode_f32_le(&t.7)?,
        last_proj_s: t.8,
        last_dev_norm: t.9,
        radius_bound: t.10,
        eval_seq: t.11,
        stable_streak: t.12,
        ineffective_streak: t.13,
        config,
    }))
}

pub(crate) fn read_rule(conn: &Connection, rule_id: &str) -> Result<Option<GovernedRule>> {
    let raw = conn
        .query_row(
            "SELECT rule_id, scope_kind, scope_key, pinned, state, machine_predicate_json,
                    prompt_clause, target_vec, gain_ema, activations, positive_settlements,
                    ttl_turns, inactive_turns, cooldown_until_eval
             FROM nomosica_rules WHERE rule_id = ?1",
            params![rule_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i32>(3)? != 0,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Vec<u8>>(7)?,
                    row.get::<_, f64>(8)?,
                    row.get::<_, u32>(9)?,
                    row.get::<_, u32>(10)?,
                    row.get::<_, Option<u32>>(11)?,
                    row.get::<_, u32>(12)?,
                    row.get::<_, u64>(13)?,
                ))
            },
        )
        .optional()?;
    let Some(r) = raw else {
        return Ok(None);
    };
    decode_rule_tuple(r).map(Some)
}

pub(crate) fn read_visible_rules(
    conn: &Connection,
    settlement_key: &str,
    pod_id: &str,
) -> Result<Vec<GovernedRule>> {
    let mut stmt = conn.prepare(
        "SELECT rule_id, scope_kind, scope_key, pinned, state, machine_predicate_json,
                prompt_clause, target_vec, gain_ema, activations, positive_settlements,
                ttl_turns, inactive_turns, cooldown_until_eval
         FROM nomosica_rules
         WHERE state != 'deleted'
           AND (
               scope_kind = 'global'
               OR (scope_kind = 'settlement' AND scope_key = ?1)
               OR (scope_kind = 'pod' AND scope_key = ?2)
           )
         ORDER BY pinned DESC, gain_ema DESC, rule_id ASC",
    )?;
    let rows = stmt.query_map(params![settlement_key, pod_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)? != 0,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Vec<u8>>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, u32>(9)?,
            row.get::<_, u32>(10)?,
            row.get::<_, Option<u32>>(11)?,
            row.get::<_, u32>(12)?,
            row.get::<_, u64>(13)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(decode_rule_tuple(item?)?);
    }
    Ok(out)
}

pub(crate) fn read_borrowable_settlement_rules(
    conn: &Connection,
    exclude_settlement: &str,
) -> Result<Vec<GovernedRule>> {
    let mut stmt = conn.prepare(
        "SELECT rule_id, scope_kind, scope_key, pinned, state, machine_predicate_json,
                prompt_clause, target_vec, gain_ema, activations, positive_settlements,
                ttl_turns, inactive_turns, cooldown_until_eval
         FROM nomosica_rules
         WHERE scope_kind = 'settlement'
           AND scope_key != ?1
           AND state = 'active'
           AND gain_ema > 0.0
         ORDER BY gain_ema DESC",
    )?;
    let rows = stmt.query_map(params![exclude_settlement], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)? != 0,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Vec<u8>>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, u32>(9)?,
            row.get::<_, u32>(10)?,
            row.get::<_, Option<u32>>(11)?,
            row.get::<_, u32>(12)?,
            row.get::<_, u64>(13)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(decode_rule_tuple(item?)?);
    }
    Ok(out)
}

pub(crate) fn read_all_rules(conn: &Connection) -> Result<Vec<GovernedRule>> {
    let mut stmt = conn.prepare(
        "SELECT rule_id, scope_kind, scope_key, pinned, state, machine_predicate_json,
                prompt_clause, target_vec, gain_ema, activations, positive_settlements,
                ttl_turns, inactive_turns, cooldown_until_eval
         FROM nomosica_rules
         WHERE state != 'deleted'
         ORDER BY pinned DESC, gain_ema DESC, rule_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)? != 0,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Vec<u8>>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, u32>(9)?,
            row.get::<_, u32>(10)?,
            row.get::<_, Option<u32>>(11)?,
            row.get::<_, u32>(12)?,
            row.get::<_, u64>(13)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(decode_rule_tuple(item?)?);
    }
    Ok(out)
}

type RuleRowTuple = (
    String,
    String,
    String,
    bool,
    String,
    Option<String>,
    String,
    Vec<u8>,
    f64,
    u32,
    u32,
    Option<u32>,
    u32,
    u64,
);

fn decode_rule_tuple(r: RuleRowTuple) -> Result<GovernedRule> {
    let machine_predicate: Option<ToolPredicate> = match r.5 {
        Some(s) => Some(serde_json::from_str(&s)?),
        None => None,
    };
    Ok(GovernedRule {
        rule_id: r.0,
        scope: GovernanceScope::from_parts(&r.1, &r.2)?,
        pinned: r.3,
        state: LifecycleState::parse(&r.4)?,
        machine_predicate,
        prompt_clause: r.6,
        target_vec: decode_f32_le(&r.7)?,
        gain_ema: r.8,
        activations: r.9,
        positive_settlements: r.10,
        ttl_turns: r.11,
        inactive_turns: r.12,
        cooldown_until_eval: r.13,
    })
}

pub(crate) fn read_probe(conn: &Connection, probe_id: &str) -> Result<Option<GovernedProbe>> {
    let raw = conn
        .query_row(
            "SELECT probe_id, scope_kind, scope_key, pinned, state, probe_kind_json,
                    weight, stats_json, snr_score, ttl_turns, inactive_turns
             FROM nomosica_probes WHERE probe_id = ?1",
            params![probe_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i32>(3)? != 0,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, f64>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, f64>(8)?,
                    row.get::<_, Option<u32>>(9)?,
                    row.get::<_, u32>(10)?,
                ))
            },
        )
        .optional()?;
    let Some(p) = raw else {
        return Ok(None);
    };
    decode_probe_tuple(p).map(Some)
}

pub(crate) fn read_visible_probes(
    conn: &Connection,
    settlement_key: &str,
    pod_id: &str,
) -> Result<Vec<GovernedProbe>> {
    let mut stmt = conn.prepare(
        "SELECT probe_id, scope_kind, scope_key, pinned, state, probe_kind_json,
                weight, stats_json, snr_score, ttl_turns, inactive_turns
         FROM nomosica_probes
         WHERE state != 'deleted'
           AND (
               scope_kind = 'global'
               OR (scope_kind = 'settlement' AND scope_key = ?1)
               OR (scope_kind = 'pod' AND scope_key = ?2)
           )
         ORDER BY pinned DESC, snr_score DESC, probe_id ASC",
    )?;
    let rows = stmt.query_map(params![settlement_key, pod_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)? != 0,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, f64>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, Option<u32>>(9)?,
            row.get::<_, u32>(10)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(decode_probe_tuple(item?)?);
    }
    Ok(out)
}

pub(crate) fn read_all_probes(conn: &Connection) -> Result<Vec<GovernedProbe>> {
    let mut stmt = conn.prepare(
        "SELECT probe_id, scope_kind, scope_key, pinned, state, probe_kind_json,
                weight, stats_json, snr_score, ttl_turns, inactive_turns
         FROM nomosica_probes
         WHERE state != 'deleted'
         ORDER BY pinned DESC, snr_score DESC, probe_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i32>(3)? != 0,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, f64>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, f64>(8)?,
            row.get::<_, Option<u32>>(9)?,
            row.get::<_, u32>(10)?,
        ))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(decode_probe_tuple(item?)?);
    }
    Ok(out)
}

type ProbeRowTuple = (
    String,
    String,
    String,
    bool,
    String,
    String,
    f64,
    String,
    f64,
    Option<u32>,
    u32,
);

fn decode_probe_tuple(p: ProbeRowTuple) -> Result<GovernedProbe> {
    let kind: ProbeKind = serde_json::from_str(&p.5)?;
    let stats: WelfordStats = serde_json::from_str(&p.7)?;
    Ok(GovernedProbe {
        probe_id: p.0,
        scope: GovernanceScope::from_parts(&p.1, &p.2)?,
        pinned: p.3,
        state: LifecycleState::parse(&p.4)?,
        kind,
        weight: p.6,
        stats,
        snr_score: p.8,
        ttl_turns: p.9,
        inactive_turns: p.10,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_rule_predicate_column_is_renamed_in_place() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE nomosica_rules (
                rule_id TEXT PRIMARY KEY,
                scope_kind TEXT NOT NULL,
                scope_key TEXT NOT NULL,
                pinned INTEGER NOT NULL,
                state TEXT NOT NULL,
                ahe_predicate_json TEXT,
                prompt_clause TEXT NOT NULL,
                target_vec BLOB NOT NULL,
                gain_ema REAL NOT NULL,
                activations INTEGER NOT NULL,
                positive_settlements INTEGER NOT NULL,
                ttl_turns INTEGER,
                inactive_turns INTEGER NOT NULL,
                cooldown_until_eval INTEGER NOT NULL
            );",
        )
        .unwrap();

        migrate_rule_predicate_column(&conn).unwrap();

        let mut stmt = conn.prepare("PRAGMA table_info(nomosica_rules)").unwrap();
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(columns.iter().any(|c| c == "machine_predicate_json"));
        assert!(!columns.iter().any(|c| c == "ahe_predicate_json"));
    }

    #[test]
    fn legacy_evaluation_table_gains_observability_columns_in_place() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE nomosica_evaluations (
                anchor_id TEXT NOT NULL,
                eval_seq INTEGER NOT NULL,
                pod_id TEXT NOT NULL,
                state_vec BLOB NOT NULL,
                step_effective INTEGER NOT NULL,
                probe_quality REAL NOT NULL,
                dev_norm REAL NOT NULL,
                radius_bound REAL NOT NULL,
                regime TEXT NOT NULL,
                raw_facts_json TEXT NOT NULL,
                PRIMARY KEY (anchor_id, eval_seq)
            );",
        )
        .unwrap();

        migrate_evaluation_metric_columns(&conn).unwrap();

        let columns = table_columns(&conn, "nomosica_evaluations").unwrap();
        assert!(columns.iter().any(|c| c == "topology_action"));
        assert!(columns.iter().any(|c| c == "rule_gain_score"));
    }
}
