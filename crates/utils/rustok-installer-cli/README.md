# rustok-installer-cli

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

`rustok-installer-cli` is the selected `rustok-cli` provider for installer
operator commands. It owns terminal-adapter mapping only and delegates plan,
preflight and seed semantics to `rustok-installer`.

Preflight and apply use the `InstallerDeployment` supplied by trusted
composition. Fresh-bootstrap hosts can pass it to
`InstallerCommandProvider::with_deployment` without opening a database. The
provider owns preparation and rollout through the shared installer port.

## Core build

Build the normal platform CLI for the minimal Core composition with
`cargo build --locked -p rustok-cli --no-default-features`. It includes
Translation and the scoped installation schema, without the full owner's
CLI providers or schema features. Build the Core server with the corresponding
Core manifest and features. The CLI still checks the signature and exact
compiled composition of the supplied base bundle. Building without this
flag preserves the existing full CLI composition; it is not a substitute for
Core or Digital Case.

For the Digital Case CLI use
`cargo build --locked -p rustok-cli --no-default-features --features digital-case`.
Pair it with the server built from `modules.digital-case.toml`, including
Media, Accounting, Flex, Digital Keys and DigiSeller. Media commands are
registered under this profile; unrelated full-distribution providers are not.
The CLI validates the same signed base identity before installation. Signing a
composition does not force its modules on for every tenant.

## Stage a signed native update

`rustok-cli install update-stage --root /absolute/instance --database-secret-ref env:UPDATE_DB`
queues replacement preparation only. Provision
`RUSTOK_INSTALL_PREPARED_UPDATE_CONFIG` as a bounded absolute JSON file with
`controller_endpoint`, `preparation`, `recovery_backup` and `tools`. Set
the separate trusted key `RUSTOK_INSTALL_UPDATE_SUPERVISOR_PUBLIC_KEY`
from host provisioning, not from the signed approval. The installer controller uses the existing
`RUSTOK_INSTALL_CONTROLLER_*` mTLS credentials. The signed document,
expected current rollout, admitted candidate, instance marker, and measured
PostgreSQL primary must all match. The candidate image must already be in
the instance's digest-addressed deployment cache. The command neither
stops the current process nor runs migrations, seeds, or acknowledges
activation. Its receipt is a preparation receipt, not an update result.

Once the candidate is Prepared, run
`install update-drain-plan --root /absolute/instance --database-secret-ref env:UPDATE_DB --rollout-id <id>`
with the still-current preparation and host config to obtain the exact
plan digest and both artifact identities. This read cannot stop a process.

`install update-maintenance --root /absolute/instance --database-secret-ref env:UPDATE_DB`
registers a separate signed maintenance decision for that exact plan. The
host provisions an absolute `RUSTOK_INSTALL_UPDATE_MAINTENANCE_CONFIG` JSON
file with `controller_endpoint`, `maintenance`, `recovery_backup` and
`tools`, plus the independent
`RUSTOK_INSTALL_MAINTENANCE_SUPERVISOR_PUBLIC_KEY`. The existing opt-in
supervisor uses its distinct drain-only certificate to pick up a live
decision. The command receipt is not evidence of a clean exit. An expired,
unclaimed decision cannot be dispatched; reconcile rather than reissuing
the same rollout's stop decision.

Once the exact clean exit is recorded,
`install update-launch-plan --root /absolute/instance --database-secret-ref env:UPDATE_DB --rollout-id <id>`
reads a launch plan, including the exit evidence digest, for the independent
launch signer. This uses the same still-current preparation trust as the
drain plan and cannot start a process.

`install update-launch --root /absolute/instance --database-secret-ref env:UPDATE_DB`
registers a separately signed `rustok.core_update_launch` decision. Provision
an absolute `RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG` JSON file containing
`controller_endpoint`, `launch_file`, `schema_evidence`, `recovery_evidence`
and `tools`. Its separate trust anchor is
`RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY`. The two evidence files must
hash to their respective digests in the signed document. The command prints
only the bounded JSON handoff: publish it atomically to the opted-in
supervisor's local handoff path. Registering a launch does not acknowledge
boot, admit workers or mark the replacement Active.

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


## Opt-in pre-provisioned Core

The default remains fail-closed. For an independently prepared first install,
the host may set `RUSTOK_INSTALL_PREPARED_CORE_CONFIG` to an absolute,
protected JSON file. It contains:

- `controller_endpoint`: the provisioned HTTPS controller origin;
- `supervisor_public_key` and `preparation`: the independent Ed25519 trust
  key and signed `CoreInstallPreparation` record from provisioning;
- `files`: absolute paths for `monolith` and `recovery_backup`;
- `tools`: the separately signed operations release, its trust key, and
  absolute package/controller/reconciler/agent paths;
- `rollout_timeout_secs`: a positive deadline of at most 300 seconds.

Set the dedicated installer mTLS variables under `RUSTOK_INSTALL_CONTROLLER`:
`_CLIENT_CERT_PEM`, `_CLIENT_KEY_PEM`, `_SERVER_CA_PEM`, and
`_SERVER_DOMAIN`. Provisioning must already have staged the exact artifact,
reserved a clean primary PostgreSQL database, and restore-tested the retained
backup. Sign the exact normalized plan and topology, the existing numeric
TCP endpoint and catalog identities, and the staged and recovery digests.
Use authorized credentials that can read `pg_control_system()` on this
target. Do not use `--create-database`, certificate reuse, or an ambient
connection shortcut. Plan discovery still works without this configuration.

Apply checks preparation before mutation and rechecks the actual target
before the first migration. A successful submission creates only the
desired Modules rollout. The independently managed executor must still
bring the monolith to health and convergence; without it, apply reports
recovery required rather than success. Do not replace or retry an outstanding
owner operation by signing new evidence under the same rollout identity.


The clean Linux stock-apply pilot uses this pre-provisioned path with a
real controller and independent loopback supervisor. It confirms that the
command returns a deployment receipt and that the exact Core keeps serving
after the CLI exits. This is not confirmation of a public or multi-node
deployment, Windows, update, or rollback. Digital Case passed the same
stock path separately, with its own exact signed composition and live
18-module catalog.
