# Agent rules for Nomosica

## Boundary (hard rule)

Nomosica is the host-agnostic automated rule and probe effectiveness calculus
positioned alongside `Acativa` and above `Hook-Engine` (`ahe`), consumed by
higher-level runtimes and host orchestrators:

- **Acativa vs. Nomosica (both dynamic, orthogonal axes)**:
  - `Acativa` is the dynamic state machine and collaboration strategy generator:
    Agents and hosts actively adjust workflow topologies, routing, claims,
    leases and hot-revisions (`hot-revision`).
  - `Nomosica` is the automated rule & probe calculus: it evaluates the
    marginal effectiveness of dual-mode rules and deterministic probes against
    externally supplied reference anchors `(O, G)`, evolving their lifecycle
    (`added` · `active` · `inactive` · `deleted`) automatically.
  - Neither `Acativa` nor `Nomosica` owns long-horizon product goals; external
    goal owners project read-only `(O, G)` reference anchors into `Nomosica`.
- `Hook-Engine` (`ahe`) retains per-harness hook lowering and execution.
  Nomosica compiles active dual-mode rules into valid `ahe` JSON programs and
  prompt envelopes rather than inventing a parallel per-harness hook runner.
- Constitutional floor rules (`pinned = true`) are structurally exempt from
  deactivation and deletion regardless of corridor stability.
- Trial rule/probe synthesis and eviction are strictly non-blocking: local
  candidates activate under bounded TTL leases and decay automatically when
  marginal gain is non-positive; global floor promotion emits an asynchronous
  proposal without stalling active pods.

## Environment fidelity (hard rule)

Agent infrastructure never launches an agent or resident runtime child with an
empty or minimal "no variables" environment — the user's machine is the source
of truth. Subprocesses inherit the real host environment plus explicit
overrides.

## Verify

`scripts/verify.sh` — `cargo fmt`, `cargo clippy`, `cargo test`, release binary
build, and Go SDK integration tests against the built `nomosica` binary.

## Signature ordering (hard rule)

Finish the implementation and `scripts/verify.sh` and publication self-checks
before requesting any signature, unlock or blessing.
