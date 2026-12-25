# Positioning

Nomosica is an automated rule and probe effectiveness calculus. It evaluates dual-mode rules and deterministic probes against externally supplied reference anchors and outcome verdicts, tracks rule marginal gain and probe signal quality, and exposes a lifecycle for rules and probes. It owns neither long-horizon goals nor workflow state machines.

Its topology output is a deterministic calculus result (`aggregate`, `disperse`, `join`, or `split`) derived from goal-anchor deviation, probe SNR, execution timing, rework, and fan-out facts. Nomosica emits hook-neutral machine predicates and prompt envelopes only; per-harness hook JSON lowering is owned by downstream hook engines and is not hardcoded here.

No direct application dependency is declared in this repository's manifests.

## Observability boundary

Metera-facing observation is an outbound read-only projection, not an inbound dependency. `evaluation_snapshot` (`nomosica.observation.v1`) projects durable state into per-anchor deviation, progress, radius and latest-evaluation facts; current rule gain EMAs; probe SNR and sample counts; and persisted topology-signal counts for `aggregate`, `disperse`, `join` and `split`. It is exposed through the runtime protocol, the Go SDK's `EvaluationSnapshot` method and `nomosica snapshot --db <path>`; repeated exports are deterministic and do not mutate governance state. The same snapshot can be rendered as bounded OpenMetrics 1.x text with `--openmetrics`, but Nomosica neither links Metera/Prometheus/OpenTelemetry nor opens a scrape listener. Counter metadata follows the OpenMetrics 1.x family convention (`nomosica_topology_signals`) while exported counter samples carry the `_total` suffix. A host that composes Nomosica with Metera owns transport, authentication, scrape access control and any cardinality policy beyond the built-in series bound.

Topology counts count only governed turn evaluations whose timing facts actually produced an efficiency assessment; stateless `evaluate_efficiency` calls do not mutate the ledger. Missing evidence stays absent rather than being exported as an invented zero-valued signal.
