# Positioning

Nomosica is an automated rule and probe effectiveness calculus. It evaluates dual-mode rules and deterministic probes against externally supplied reference anchors and outcome verdicts, tracks rule marginal gain and probe signal quality, and exposes a lifecycle for rules and probes. It owns neither long-horizon goals nor workflow state machines.

Its topology output is a deterministic calculus result (`aggregate`, `disperse`, `join`, or `split`) derived from goal-anchor deviation, probe SNR, execution timing, rework, and fan-out facts. Nomosica emits hook-neutral machine predicates and prompt envelopes only; per-harness hook JSON lowering is owned by downstream hook engines and is not hardcoded here.

No direct application dependency is declared in this repository's manifests.
