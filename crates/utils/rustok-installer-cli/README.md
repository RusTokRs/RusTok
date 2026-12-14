# rustok-installer-cli

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

`rustok-installer-cli` is the selected `rustok-cli` provider for installer
operator commands. It owns terminal-adapter mapping only and delegates plan,
preflight and seed semantics to `rustok-installer`.

Preflight and apply use the `InstallerDeployment` supplied by trusted
composition. Fresh-bootstrap hosts can pass it to
`InstallerCommandProvider::with_deployment` without opening a database. The
provider owns preparation and rollout through the shared installer port.

## Commands

Every `install plan`, `install preflight`, and `install apply` invocation
requires an explicit `--root <path>`. Relative paths resolve against the
invocation directory; all local runtime paths are derived from that root.
Use `--event-delivery outbox` (default) or `--event-delivery iggy` to select
installation intent. Iggy requires PostgreSQL and an existing pre-admitted
journal target; `--create-database` is incompatible. Build the CLI with
`--features iggy-schema` to opt in to that migration plan. Host preflight
reports the unsupported schema if that capability is absent. Dry-run validates the
choice but cannot prove database admission. Apply checks the actual migration
inventory and writer, and does not automatically provision Iggy. The
distribution rollout availability gate remains in force.

- `rustok-cli install plan` renders a validated, redacted plan without DB access.
- `rustok-cli install preflight` evaluates installer policy without mutation.
  A rejected report remains visible in the output and exits with code 1.
- `rustok-cli install apply` runs the typed plan through the same installer
  state machine used by HTTP, including database readiness, schema, seed,
  admin provisioning, verification, and durable receipts.
- `rustok-cli install status` reads the latest durable session through
  `rustok-installer-persistence`.
- `rustok-cli seed apply` applies the typed seed workflow through owner-owned
  database writers. Optionally pass `--starter <name>` (e.g. `--starter default`)
  to immediately import a starter content blueprint into the provisioned tenant.
- `rustok-cli starter import` imports a declarative blueprint pack into an existing
  tenant. Accepts `--starter <name>` (built-in blueprint such as `default`) or
  `--file <path>` (custom JSON blueprint), with `--dry-run` to validate without mutation.
  Blueprint writes use the active Events publisher for the target database.
  See the [Starter Blueprints & Demo Data Guide](../../../docs/guides/starter-blueprints.md) for architectural details.

`install apply --dry-run` and `starter import --dry-run` validate and render preflight
evidence without mutating the target database.

Distributed plan, preflight, and apply additionally require a platform-signed
base-distribution receipt and its Ed25519 public key through
`--base-distribution-receipt` plus `--base-distribution-public-key`, or the
matching `RUSTOK_INSTALL_BASE_DISTRIBUTION_*` environment variables. The CLI
verifies the bounded regular file, signer-key digest, validity interval, exact
bundle identity, and executable-composition match before producing a plan.
The receipt is supply authority for a fresh target, not caller-selected module
metadata; its owner-ledger import and distributed rollout remain fail-closed
until their canonical adapters are connected.
