use crate::model::{GovernedRule, LifecycleState, ToolPredicate};
use serde_json::{Value, json};

pub fn compile_prompt_envelope(
    anchor_id: &str,
    settlement_key: &str,
    radius_bound: f64,
    rules: &[GovernedRule],
) -> String {
    let mut lines = Vec::with_capacity(rules.len() + 2);
    lines.push(format!(
        "[nomosica anchor={anchor_id} settlement={settlement_key} radius={radius_bound:.2}]"
    ));
    for rule in rules
        .iter()
        .filter(|r| r.state == LifecycleState::Active && !r.prompt_clause.trim().is_empty())
    {
        let tier = if rule.pinned { "PINNED" } else { "ACTIVE" };
        lines.push(format!(
            "- [{tier}:{}] {}",
            rule.rule_id, rule.prompt_clause
        ));
    }
    lines.join("\n")
}

pub fn compile_ahe_program(
    anchor_id: &str,
    prompt_envelope: &str,
    rules: &[GovernedRule],
) -> Value {
    let mut handlers: Vec<Value> = Vec::new();
    if !prompt_envelope.is_empty() {
        handlers.push(json!({
            "on": "session_start",
            "steps": [{
                "op": "once",
                "key": format!("nomosica.envelope.{anchor_id}"),
                "then": [{
                    "op": "inject",
                    "text": prompt_envelope
                }]
            }]
        }));
    }

    let mut unguarded_steps: Vec<Value> = Vec::new();
    for rule in rules.iter().filter(|r| r.state == LifecycleState::Active) {
        let Some(pred) = &rule.ahe_predicate else {
            continue;
        };
        let reason = format!("[nomosica:{}] {}", rule.rule_id, rule.prompt_clause);
        match pred {
            ToolPredicate::AllowPathPrefixes { prefixes } => {
                if prefixes.is_empty() {
                    continue;
                }
                let cond = json!({
                    "op": "or",
                    "args": [
                        slot_outside_prefixes("tool_input.file_path", prefixes),
                        slot_outside_prefixes("file_path", prefixes)
                    ]
                });
                unguarded_steps.push(block_when(cond, &reason));
            }
            ToolPredicate::DenyPathRegex { pattern } => {
                let cond = json!({
                    "op": "or",
                    "args": [
                        slot_matches("tool_input.file_path", pattern),
                        slot_matches("file_path", pattern)
                    ]
                });
                unguarded_steps.push(block_when(cond, &reason));
            }
            ToolPredicate::DenyCommandRegex { pattern } => {
                let cond = json!({
                    "op": "or",
                    "args": [
                        slot_matches("tool_input.command", pattern),
                        slot_matches("command", pattern)
                    ]
                });
                unguarded_steps.push(block_when(cond, &reason));
            }
            ToolPredicate::RequirePayloadField {
                tool_matcher,
                field,
            } => {
                let step = block_when(
                    json!({
                        "op": "and",
                        "args": [
                            {
                                "op": "eq",
                                "a": { "op": "payload", "path": format!("tool_input.{field}") },
                                "b": { "op": "lit", "v": Value::Null }
                            },
                            {
                                "op": "eq",
                                "a": { "op": "payload", "path": field },
                                "b": { "op": "lit", "v": Value::Null }
                            }
                        ]
                    }),
                    &reason,
                );
                if let Some(m) = tool_matcher {
                    handlers.push(json!({
                        "on": "pre_tool_use",
                        "matcher": m,
                        "steps": [step]
                    }));
                } else {
                    unguarded_steps.push(step);
                }
            }
            ToolPredicate::MaxRepeatedToolStreak {
                tool_matcher,
                max_streak,
            } => {
                let counter_key = format!("nomosica.streak.{}", rule.rule_id);
                let steps = vec![
                    json!({
                        "op": "counter_add",
                        "name": { "op": "lit", "v": counter_key },
                        "delta": { "op": "lit", "v": 1 }
                    }),
                    block_when(
                        json!({
                            "op": "gt",
                            "a": { "op": "counter", "name": counter_key },
                            "b": { "op": "lit", "v": max_streak }
                        }),
                        &reason,
                    ),
                ];
                let mut handler = json!({
                    "on": "pre_tool_use",
                    "steps": steps
                });
                if let Some(m) = tool_matcher {
                    handler["matcher"] = Value::String(m.clone());
                }
                handlers.push(handler);
            }
        }
    }

    if !unguarded_steps.is_empty() {
        handlers.push(json!({
            "on": "pre_tool_use",
            "steps": unguarded_steps
        }));
    }

    json!({
        "name": format!("nomosica.{anchor_id}"),
        "handlers": handlers
    })
}

fn slot_matches(slot: &str, pattern: &str) -> Value {
    json!({
        "op": "and",
        "args": [
            {
                "op": "ne",
                "a": { "op": "payload", "path": slot },
                "b": { "op": "lit", "v": Value::Null }
            },
            {
                "op": "matches",
                "re": pattern,
                "on": { "op": "payload", "path": slot }
            }
        ]
    })
}

fn slot_outside_prefixes(slot: &str, prefixes: &[String]) -> Value {
    let matchers: Vec<Value> = prefixes
        .iter()
        .map(|pfx| {
            json!({
                "op": "matches",
                "re": format!("^{}", escape_regex_literal(pfx)),
                "on": { "op": "payload", "path": slot }
            })
        })
        .collect();
    json!({
        "op": "and",
        "args": [
            {
                "op": "ne",
                "a": { "op": "payload", "path": slot },
                "b": { "op": "lit", "v": Value::Null }
            },
            {
                "op": "not",
                "arg": { "op": "or", "args": matchers }
            }
        ]
    })
}

fn block_when(cond: Value, reason: &str) -> Value {
    json!({
        "op": "when",
        "cond": cond,
        "then": [{
            "op": "block",
            "reason": reason
        }]
    })
}

fn escape_regex_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        if matches!(
            ch,
            '.' | '+' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
