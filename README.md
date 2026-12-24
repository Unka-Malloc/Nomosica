# Nomosica

**Nomosica — Automated Rule & Probe Effectiveness Calculus.**

A host-agnostic Rust runtime and Go SDK. Nomosica evaluates the marginal effectiveness of **dual-mode rules** and **deterministic probes** against externally supplied reference anchors $(O \to G)$ and outcome verdicts, evolving both through a shared non-blocking lifecycle (`added` · `active` · `inactive` · `deleted`).

Nomosica owns neither long-horizon product goals (`Telostate` / host domain) nor dynamic collaboration workflow state machines (`Acativa`). External goal owners project read-only `(O, G)` reference anchors into Nomosica; Nomosica measures orthogonal drift ($\mathbf{e}_\perp$), computes rule marginal gain and probe signal-to-noise ratio (Welford SNR), and compiles active rules into `Hook-Engine` (`ahe`) JSON programs and prompt envelopes.

## Architecture

```text
Telostate / Host Goal Owner ──(bind/reanchor O, G + outcome truth)──┐
                                                                    ▼
┌──────────────────────────────────────────────────────────────────────┐
│ Nomosica (Automated Rule & Probe Calculus)                           │
│  ├── vector      reference-axis projection, orthogonal drift e_perp  │
│  ├── model       shared 4-state lifecycle for Rules & Probes,        │
│  │               pinned constitutional floor, Welford SNR tracker    │
│  ├── regulator   effectiveness EMA, hysteresis thermostat,           │
│  │               vector borrowing, TTL eviction, async promotions    │
│  ├── ahe_bridge  compiles active dual-mode rules -> ahe JSON program │
│  └── store       SQLite (WAL) atomic rule, probe & evaluation store  │
└──────────────────────────────────┬───────────────────────────────────┘
                                   ▼
                         Hook-Engine (ahe)
                PreToolUse block + SessionStart inject
```

## Crate & SDK layout

- `crates/nomosica` — core library (`vector`, `model`, `ahe_bridge`, `regulator`, `store`, `protocol`) and the `nomosica` CLI (`serve`, `bind`, `bundle`, `evaluate`, `anchor`).
- `sdk/go` — zero-dependency Go client speaking `nomosica.runtime.v1` NDJSON over stdio while preserving host environment fidelity (`os.Environ()`).

## License

Apache-2.0. See [`LICENSE`](LICENSE).

## Verify

```sh
./scripts/verify.sh
```
