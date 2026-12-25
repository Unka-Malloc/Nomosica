use crate::model::{GovernedRule, LifecycleState};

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
