# Nomosica

**Nomosica — Automated Rule & Probe Effectiveness Calculus.**

A host-agnostic Rust runtime and Go SDK. Nomosica evaluates the marginal effectiveness of **dual-mode rules** and **deterministic probes** against externally supplied reference anchors $(O \to G)$ and outcome verdicts, evolving both through a shared non-blocking lifecycle (`added` · `active` · `inactive` · `deleted`).

Nomosica owns neither long-horizon product goals (`Telostate` / host domain) nor dynamic collaboration workflow state machines (`Acativa`). External goal owners project read-only `(O, G)` reference anchors into Nomosica; Nomosica measures orthogonal drift ($\mathbf{e}_\perp$), computes rule marginal gain and probe signal-to-noise ratio (Welford SNR), and emits hook-neutral machine predicates plus prompt envelopes. Per-harness hook lowering and execution remain outside Nomosica, so the core has no hardcoded hook JSON program or fixed workflow preset.

Nomosica also exposes a pure efficiency/goal-deviation calculus. Given a goal-anchor observation, probe SNR, execution timing, rework, and fan-out facts, `evaluate_efficiency` deterministically returns a rule gain score and one of the `aggregate`, `disperse`, `join`, or `split` topology adjustment signals with auditable evidence scores. Derived arithmetic uses a documented saturation policy: overflowing magnitudes saturate at the maximum finite `f64` magnitude with sign preserved, and any remaining non-finite derived value is rejected instead of serialized as JSON `null`.

For Metera-facing observation, Nomosica exposes `evaluation_snapshot` (`nomosica.observation.v1`) as a read-only projection over durable evaluation state. The snapshot carries per-anchor latest deviation, progress, radius and evaluation facts; non-deleted rule gain EMAs; probe SNR and sample counts; and persisted `aggregate`/`disperse`/`join`/`split` topology-signal counts. It is plain JSON over the runtime protocol and CLI, with optional bounded OpenMetrics rendering, and it uses no Metera, Prometheus, OpenTelemetry or network-server dependency. The host owns any scrape route and access boundary.

## Architecture

```text
Telostate / Host Goal Owner ──(bind/reanchor O, G + outcome truth)──┐
                                                                    ▼
┌──────────────────────────────────────────────────────────────────────┐
│ Nomosica (Automated Rule & Probe Calculus)                           │
│  ├── vector      reference-axis projection, orthogonal drift e_perp  │
│  ├── model       shared 4-state lifecycle for Rules & Probes,        │
│  │               pinned constitutional floor, Welford SNR tracker    │
│  ├── efficiency  pure efficiency/deviation + topology-signal calculus│
│  ├── observability zero-dep read-only evaluation snapshots           │
│  ├── regulator   effectiveness EMA, hysteresis thermostat,           │
│  │               vector borrowing, TTL eviction, async promotions    │
│  ├── prompt      hook-neutral prompt envelope projection             │
│  └── store       SQLite (WAL) atomic rule, probe & evaluation store  │
└──────────────────────────────────┬───────────────────────────────────┘
                                   ▼
              host orchestrators and per-harness hook lowerers
```

## Crate & SDK layout

- `crates/nomosica` — core library (`vector`, `model`, `efficiency`, `observability`, `prompt_envelope`, `regulator`, `store`, `protocol`) and the `nomosica` CLI (`serve`, `bind`, `bundle`, `evaluate`, `anchor`, `snapshot`, `efficiency`).
- `sdk/go` — zero-dependency Go client speaking `nomosica.runtime.v1` NDJSON over stdio while preserving host environment fidelity (`os.Environ()`).

## Read-only observability snapshot

Hosts can export the latest durable evaluation snapshot without adding any observability library or network listener to Nomosica:

```sh
nomosica snapshot --db state.sqlite                 # structured JSON
nomosica snapshot --db state.sqlite --openmetrics   # bounded OpenMetrics 1.x text
```

The runtime protocol exposes the same read-only projection as `evaluation_snapshot`, and the Go SDK exposes it as `EvaluationSnapshot`. The JSON schema is `nomosica.observation.v1`; the OpenMetrics rendering is deterministic and exports at most 512 domain series, with `nomosica_export_truncated` reporting whether the bound was hit. Gauge families cover anchor deviation, deviation pressure, corridor radius, latest probe quality, latest pure rule gain, current rule gain EMA and probe SNR. Persisted topology-signal totals use the OpenMetrics 1.x counter convention: family metadata is `nomosica_topology_signals`, while samples are exported as `nomosica_topology_signals_total` with `anchor_id`, `settlement_key` and `signal` labels. Metera or another host remains responsible for transport, authentication and scrape access control.

## License

Apache-2.0. See [`LICENSE`](LICENSE).

## Verify

```sh
./scripts/verify.sh
```

Release preflight (after the release commit leaves the tree clean):

```sh
cargo publish --dry-run
```
