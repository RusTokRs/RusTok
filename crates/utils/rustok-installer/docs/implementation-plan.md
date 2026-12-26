# Implementation Plan for `rustok-installer`

## Functional preset delivery

The cross-component [Module Presets and Installation Plan](../../../../docs/modules/module-presets-plan.md) owns the functional selection, default AI, opt-in infrastructure, preset preview, installer/UI wiring and demo-data milestones. It extends the existing installer contracts and rollout path; it does not replace this owner plan or change the current runtime behavior. Record preset progress there rather than duplicating its checklist here.

## Current state

`rustok-installer` owns the neutral install-plan, preflight, state-machine,
secret-reference, receipt, checksum, and seed-workflow contracts. Its
`InstallProfile` expresses frontend/build intent (`dev_local`, `monolith`,
`hybrid_admin`, and `headless_leptos`) and is not deployment
authority. `InstallTopology` records the selected role-to-surface assignment
and an optional host-only `InstallDistributionBinding` containing the exact
public preparation ID, distribution release ID, bundle-root digest, role-set
digest, and the exact role-to-artifact digest list. Every topology is invalid without that binding: a monolith is
the same role-bundle contract with one role, not a deployment shortcut.

InstallTopology also records the requested Events delivery
(`InstallEventDelivery::Outbox` or `Iggy`), independently of frontend profile.
The CLI and setup wizard feed the same typed choice and redacted snapshot.
The shared SeaORM adapter checks migration selection and durable writer
admission before schema/session mutations and rechecks before seed. A
prepared standalone Iggy database is required today; automatic infrastructure
provisioning and first-route activation in the executor remain open.
The check does not certify a live broker or distribution rollout.

Next.js is optional, external, and manually deployed, so it is not installer
topology or apply state. The former Next-specific profile and compatibility
alias have been removed from the canonical executable contract.

The canonical apply sequencing now runs in `rustok-installer`; `apps/server`
provides only HTTP composition for the setup surface. The shared
`rustok-installer-persistence` adapter owns SeaORM database, durable-state,
and bootstrap writer composition rather than server models or duplicated CLI
adapters. The
platform CLI has `install plan`, `install preflight`, `install apply`,
`install status`, and seed providers. The CLI uses the same state machine with
a shared SeaORM adapter; this is monolith bootstrap plumbing, not evidence
that production bundle deployment is implemented.

The independent Axum-to-`rustok-build` per-role activation adapter has been
removed with all repository-owned callers. The shared executor creates one
complete distribution deployment request and accepts one receipt containing
exact per-role observations. The server HTTP adapter now resolves a
host-selected release through the current admitted `rustok-modules` ledger.
Unbound CLI and HTTP apply refuse deployment before target mutation.
The [prepared CLI provider](../../rustok-installer-cli/src/lib.rs) has
completed signed monolith first installs for Core and Digital Case on
pre-provisioned Linux with PostgreSQL and loopback ingress.

## Pilot acceptance order

Start after [contract migration and build verification](../../../../docs/roadmaps/platform-delivery.md#start-here).
Use the approved selection and artifacts without resolving new dependencies
at the target. Exercise tenant withdrawal, restore and replay before sale.

1. Repeat the [two installs](../../../../docs/modules/module-presets-plan.md#first-end-to-end-scenario)
   for one release candidate from packaged artifacts and documented host
   prerequisites. Verify preflight, apply, status, restart, artifact identity,
   migrations, administrator login and bounded refusal of a changed bundle.
   Hand the installed instance to the [operator scenario](../../../modules/rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario).
2. Exercise HTTP admission with the same trusted inputs and compare redacted
   receipts. Test interruption before and after durable writes. Respect
   [job quarantine](../../../../DECISIONS/2026-11-24-installer-http-job-crash-quarantine.md)
   and reconcile the target before retry. Prove no duplicated seed, admin
   or deployment effects. Preserve the unbound refusal tests.
3. Carry the [Content recovery work](#first-production-distribution-scenario)
   through authorized cutover and repeat on the pilot with retained user
   data. Test an incompatible predecessor refusal separately from a
   compatible rollback and a restore into an isolated database.

## Instance placement

The current plan consumes the one canonical instance placement owned by
`rustok-runtime`. It accepts one trusted
operator-selected instance root on any supported operating system, resolves a
relative input against the installer invocation directory, and derives one
portable relative layout. Its normalized physical path is restart/placement
evidence only and never release, module, migration, object, or cross-node
operation identity.

## FFA/FBA boundary

- FFA status: `not_applicable`
- FBA status: `boundary_ready`
- Structural shape: `no_module_owned_ui`
- This crate owns policy and typed orchestration contracts only. `rustok-cli`
  owns terminal parsing and output; `apps/server` owns HTTP request handling;
  a wizard is a client of the same typed executor. Domain modules retain their
  own seed and lifecycle behavior.
- The feature-neutral surface is browser-safe and exposes the shared plan,
  state, receipt, preflight, deployment, secret, and executor contracts. The
  default `seed-runtime` feature owns native seed execution and its platform
  role dependency; browser clients disable it because they cannot execute seed
  owner ports.

## Target topology contract

The installer must accept one canonical installation manifest that selects one
of the following topologies:

Before topology-specific work, the trusted local adapter binds the selected
instance root and derives `config`, `operations`, `releases`, `sources`,
`storage`, `data`, `state`, `work`, `cache`, `logs`, and `run` subtrees. The
default local/monolith installation is self-contained there. Distributed
adapters may map individual subtrees to external providers without changing
logical keys or lifecycle.
The CLI exposes it as local `--root <path>` install input; a remote wizard can
use only a root selected or allowlisted by its trusted host adapter.

| Topology | Result | Installation rule |
| --- | --- | --- |
| `monolith` | One immutable role bundle contains the monolith role, selected Leptos surfaces, generated registries, browser assets, and selected native module artifacts. | Consume the admitted bundle, pre-stage the monolith role, verify the pre-install recovery boundary, apply schema/seed/admin once, then start and observe the role. |
| `distributed` | One immutable role bundle contains the exact artifacts for selected roles such as `api`, `admin_ssr`, `storefront_ssr`, `worker`, and `registry`. | Consume the same admitted bundle, pre-stage every assignment, verify the pre-install recovery boundary, apply shared schema/seed/admin once, then start and observe every role without repeating database work. |

`rustok-distribution` selects artifacts, `rustok-build` constructs and validates
the canonical role plan, the static-distribution worker alone executes and
publishes it, and `rustok-modules` owns release admission, desired rollout,
observed rollout, and recovery. Production installer apply consumes one
owner-admitted complete bundle or the platform-signed base-distribution receipt
used only to bootstrap a fresh owner ledger; build/publication is a separate
preparation operation and cannot become an apply-time dependency. The trusted
host binds exact distribution release ID, digest-pinned OCI bundle reference
and root digest, and role-set digest before preflight; compile-time composition identity is only a
compatibility check. `rustok-installer` requests one complete distribution
deployment through a typed port; it must not invoke Cargo, compose host routers,
embed deployment-provider logic, or activate a release.
The outside deployment controller and node agent come from a separately
signed, digest-pinned operations-tool release installed by the host
provisioner/service supervisor. Installer preflight binds its exact
package/component/target digests and external protocol revision; candidate
roles and install apply never install or update those tools.
Module selection remains distinct from schema composition: the globally
composed `rustok-migrations::Migrator` is applied once and tenant enablement is
performed afterwards.

## Open results

1. **Complete the canonical placement and topology descriptor.**
   The shared installer input now carries one trusted operator-selected
   instance root and canonical relative layout. The host accepts Windows, Unix,
   and relative paths, normalizes them once, requires an absent/empty root or
   exact resumable marker/pending marker, rejects nonempty unmarked and nested
   roots, and keeps the physical path out of release/module/migration/object
   identity. `InstallTopology` defines
   role identifiers, role-to-surface assignments,
   composition revision/hash, and validation that every selected surface has
   exactly one owner. Map existing `InstallProfile` values into this descriptor
   without treating them as deployment topology aliases.
   External Next.js deployment is never represented as an installer role,
   surface, readiness check, or completion gate.
   Extend the canonical unversioned install plan in place so the trusted host
   binds the exact public `preparation_id`, owner distribution release,
   digest-pinned OCI bundle reference and root, and role-set digest from owner admission or a signed
   fresh-bootstrap receipt. Include
   them in preflight, checksum, deployment request, observations, and terminal
   receipt; a wizard-supplied value is ignored/rejected.
   The placement, descriptor, and trusted selected-distribution revision/hash
   binding are implemented. A plan represents monolith and distributed
   topology, serializes deterministically, and rejects duplicated/missing role
   ownership. The canonical exact-bundle type and role-set validation are
   implemented. HTTP clears any client-supplied binding and now resolves a
   host-selected release ID through the current admitted `rustok-modules`
   ledger, which returns the exact preparation, digest-pinned bundle reference,
   bundle-root, and role-set
   identity. Strict signed fresh-bootstrap receipt resolution is implemented
   for HTTP and CLI hosts: the signature, signer-key digest, validity interval,
   exact bundle identity, and host composition are checked before mutation,
   and ambiguous owner-ledger/receipt configuration is rejected. Import into
   the owner ledger is implemented. The external first-install launch now
   retains the exact Core process while the Modules owner records `Healthy`.
   The installer still requires owner convergence rather than accepting
   `Activating`. The child validates the same independently signed
   preparation against its node, release, artifact, instance and actual
   PostgreSQL identity at startup; another database on the same endpoint
   cannot pass that check. The private pipe separately admits worker startup
   and loopback application HTTP. The independent `native_first_install`
   agent now owns a separate loopback ingress, publishes `Active` after
   real HTTP through that ingress and retains the live child and owner lease.
   It closes ingress and records stopped on a confirmed supervised shutdown.
   The Core CLI now selects the same minimal composition and scoped
   migration inventory as the signed Core bundle. The pre-provisioned
   `rustok-cli install apply` entry point passed on fresh disposable Linux
   PostgreSQL with a separate controller, executor and real loopback
   ingress. The separate Digital Case build and stock invocation also
   passed on fresh disposable Linux PostgreSQL, retaining Media,
   Accounting, Flex, Digital Keys and DigiSeller in the 18-module catalog.
   Packaging service configuration, public ingress, Windows acceptance,
   replacement and recovery remain separate work.
   Bounded failed-install cleanup also remains open: failed layout
   preparation preserves its exact marker and never deletes the selected root.
   The canonical runtime layout owner now rejects redirected or ambiguous
   ownership markers, non-nil ID violations, foreign path components and
   nested roots (including pending ancestors) before creating or promoting
   any marker. [Focused layout admission](../../../../.github/workflows/runtime-layout-admission.yml)
   checks that the pending witness/root and unrelated files survive refusal.
   [Run 51838413397](https://github.com/RusTokRs/RusTok/actions/runs/51838413397)
   passed nine exact runtime layout regressions, one feature-neutral installer
   placement regression and scoped formatting on `6e52a32dd283e148f73d96b598a4ec9717b1b382`.
   This is not evidence of actual cleanup, durable database rollback or install.
   **Done when:** a trusted local plan can select any supported instance root,
   derive the same logical layout, represent monolith and distributed
   installations, serialize deterministically, and reject unsafe roots plus
   duplicated/missing role ownership without mixing physical paths into release
   identity. **Verification:** Windows/Unix/relative-root fixtures, independent
   multi-instance and exact-resume fixtures, failed-attempt cleanup proving the
   selected root and unrelated files survive, focused topology tests, and
   deterministic identity fixtures that remain equal across different physical
   roots.

2. **Extract the host-specific apply pipeline behind installer ports.**
   Add narrow ports for trusted instance-layout preparation, database
   readiness, schema application, tenant seed,
   admin provisioning, exact admitted/base-bundle resolution and revalidation,
   bootstrap-receipt import, and owner deployment hand-off. Build submission
   belongs to the separate release-preparation operation and is not an apply
   port. Move orchestration sequencing into this crate; keep SeaORM, Axum,
   background jobs, and credential resolution in adapters.
   The durable session/receipt adapter is already outside the HTTP host in
   `rustok-installer-persistence`. Typed database, schema, persistence, seed,
   admin and verification port contracts now live in `rustok-installer`; the
   server HTTP adapter invokes the shared state machine. **Done when:**
   server HTTP and CLI adapters invoke one executor and no server-local install
   state machine remains.
   **Verification:** installer sequencing tests using fakes plus adapter
   contract tests.

3. **Register the platform CLI install provider.**
   `rustok-cli install plan|preflight|apply|status` is registered through the
   generated CLI registry. The provider renders structured output and uses the
   same executor as the HTTP adapter; apply opens the target database itself so
   it can create it when requested.
   **Done when:** no `rustok-server install ...` parser or command path exists.
   **Verification:** CLI registry generation check and focused provider tests.
   The CLI plan/preflight/apply-dry-run share strict normalized option and
   admitted module-selection validation at the adapter boundary, including
   ambiguous secret inputs, invalid booleans and missing option values.
   Plan rejects a signed bundle lacking the requested topology roles; dry-run
   also validates execution-only lock options. A policy refusal in real apply
   with a composed deployment provider produces the same redacted preflight
   report rather than an unstructured error. The pre-existing unconfigured
   apply remains fail-closed before target resolution. The focused Core CLI
   [preflight workflow](../../../../.github/workflows/installer-cli-preflight.yml)
   exercises these refusals without an ambient runtime database or any actual
   installation. [Run 51836548305](https://github.com/RusTokRs/RusTok/actions/runs/51836548305)
   on `47405e71b39e79de4ea3d7cd2065dfea8cc7d4a1` passed all seven exact Core
   CLI regressions and scoped formatting. When the shared executor returns a
   classified failure, CLI now projects that classification as a redacted
   nonzero outcome with the requested session ID and a safe next action.
   The correlation ID is bound by the CLI before execution but does not prove
   durable session creation. Refusal prompts a review of preflight and host
   preparation; recovery-required prompts exact target reconciliation before
   retry. No adapter error text, rollback claim, automatic retry or restore
   is emitted. The focused workflow covers redaction and lock/session
   correlation plus the existing owner-side pre/post-mutation cases.
   [Run 51840236786](https://github.com/RusTokRs/RusTok/actions/runs/51840236786)
   on `ccb5204c178445a0543b88f92597b903db8c5c40` passed all nine CLI and
   three owner mock-port cases and scoped formatting.
   Exact status now accepts the requested session ID on the explicitly
   configured target runtime database, distinguishes absent/unknown evidence
   and publishes only redacted session and receipt metadata. It preserves
   latest status without an ID and does not fall back to latest on an
   exact miss. Re-reading the session rejects a changed observation; no
   atomic cross-read or target recovery proof is claimed. The focused CI
   uses a dedicated fresh PostgreSQL service, canonical owner bootstrap,
   two fixture sessions and receipts, and the stock Core CLI.
   [Run 51841820729](https://github.com/RusTokRs/RusTok/actions/runs/51841820729)
   on `beeb97e960a49bd7aed3bf24de13155d2415306e` passed 11 CLI unit, three
   owner mock-port and one real PostgreSQL fixture test; the stock Core
   binary build and exact/latest/missing status, bounded startup refusal,
   secret redaction and scoped formatting checks also passed. The fixture
   compared the unchanged session/receipt rows after diagnostic reads.
   Process-loss and actual backup reconciliation on an installed release remain open.

4. **Implement the shared admitted-bundle installation pipeline.**
   Use this pipeline for monolith and distributed topologies. Resolve and
   revalidate an owner-admitted bundle or exact platform-signed fresh-bootstrap
   receipt binding its public `preparation_id`, pre-stage all candidate-only
   role assignments, verify the
   empty/fresh target and pre-install recovery evidence, create the minimal
   owner schema, import/revalidate the bootstrap receipt into the sole
   `rustok-modules` ledger, then run the remaining exact migration plan once.
   Seed tenant/modules/admin once, start the pre-staged roles, observe complete
   convergence, and persist one receipt linking the install session to the
   immutable bundle. The pre-schema bootstrap journal and post-schema owner
   operation hand off idempotently under one fresh
   `install_transition_correlation_id`; the base bundle `preparation_id` is a
   read-only supply reference and is never reused for installer idempotency,
   logging, or correlation authority. Build or publication
   is not part of apply. Before mutation, verify the independently installed
   signed operations-tool release, exact controller/agent/target digests, and
   external protocol revision. Fail closed when it is missing, incompatible,
   or not locally recoverable. Subsequent tool upgrade is the
   `operations_tool_maintenance` class in the same canonical `rustok-modules`
   operation ledger and fleet fence; the host supervisor is only its narrow
   executor and retains the predecessor tools.
   The typed executor, HTTP adapter, CLI adapter, minimal owner migrator, and
   transactionally idempotent signed-receipt import are implemented. The
   remaining work in this item is pre-staging/recovery evidence, the durable
   desired/observed deployment hand-off, and crash-injection verification.
   The executor now requires evidence for the exact session, topology,
   normalized placement and redacted plan before writing the instance
   layout or touching the target database. The local host verifier must
   authenticate independently provisioned tools and confirm staged roles
   and the actual target's recovery point. Missing or mismatched evidence
   refuses apply; accepted evidence is recorded with the preflight receipt.
   The installer persistence adapter can project observed success from one
   Modules-ledger snapshot: the session-bound desired rollout must be
   converged, its exact release still active, and each role active with the
   admitted artifact digest and health evidence. This is not a substitute
   for the controller creating and binding an authenticated rollout.
   The binding uses one stable operation key per install session. The
   controller must retain its original command and revision fences on
   retry; observation uses that same authenticated owner and reads the
   matching command receipt, not an arbitrary rollout ID or a separate
   database connection. Changing a release under the same session is not
   permission to create another rollout. The deployment request carries the
   same staging and recovery references accepted before mutation. Their digest
   participates in the owner command's replay identity and is recorded in the
   installer deploy receipt; changing either reference cannot replay success.
   An owner-issued node claim now includes the aggregate rollout phase so an
   agent can distinguish health checks from permission to activate.
   HTTP and CLI now resolve the same host-selected `InstallerDeployment`
   adapter. HTTP captures the binding before creating the job and carries it
   into the asynchronous executor. The CLI uses one binding for both
   preflight and apply. Its bootstrap composer can inject that binding
   before opening a runtime database. A host binding verifies the independently
   signed operations-tool release, owner protocol, and exact provisioned package
   and component bytes. It then requires a live dedicated mTLS identity
   probe matching that exact signed release before delegating preparation
   or rollout. The controller can serve the probe with no target database;
   it verifies its own executable before listening. This is not evidence of
   target staging, recovery, or serving readiness. The CLI now supports an
   explicitly provisioned first-install Core provider: it verifies signed
   staging and restore-tested backup evidence, rechecks the existing database
   before migration, and hands off the exact authorized rollout to Modules.
   The unconfigured entrypoints remain fail-closed. The provider cannot
   report success until an independent managed role actually converges.
   The current [node controller](../../../workers/rustok-artifact-node-controller/README.md)
   handles assignments and observations for authenticated agents. Installer
   bootstrap still needs an independently authorized controller to verify
   preparation before target writes and submit the exact rollout through
   the Modules owner. Keep node credentials scoped to agent operations.

   The missing rollout capability is checked before HTTP job admission and
   before CLI apply binds the target. CLI/HTTP module verification parity
   remains a rollout integration gate; do not treat the standalone seed
   policy as proof of the HTTP host's serving policy.
   **Done when:** a resumed apply is idempotent, verifies the observed bundle,
   uses bounded cleanup only before durable state, and otherwise reports the
   common recovery-required outcome with its restore action.
   `FreshInstallCleaned` is limited to pre-durable cleanup. Every failure after
   durable state uses `RecoveryRequired` plus an exact typed recovery action;
   no adapter may translate it into a successful rollback.
   **Verification:** targeted PostgreSQL monolith fixture plus crash injection
   before/after recovery-point, schema, seed, role start, and traffic switch;
   signed-tool digest/protocol mismatch denial; and a candidate-server-down
   resume using the independently installed controller/agent package.

5. **Complete multi-role topology in the shared installation pipeline.**
   The independent per-role build/release hand-off has been removed. The
   shared contract produces one immutable deployment descriptor for the exact
   admitted or fresh-bootstrap role bundle and waits for the owner-controlled
   desired/observed rollout to converge. It records one durable deployment
   receipt with per-role observations and validates exact role/surface coverage,
   artifact digests against the admitted per-role list, and health references. The exact owner release resolver
   is implemented; the controller and per-node convergence remain open. Do not
   expose an independent active-release mutation or release head through
   `rustok-build`, `apps/server`, HTTP, GraphQL, native, or CLI adapters.
   The schema, tenant seed, and admin provisioning stages run once for the
   shared database; node and role retries must not repeat them. Multi-role
   topology validation rejects a role claiming another role's surface. Static
   build inputs retain exact role runtime modes, generated registries, selected
   Leptos artifacts, and browser asset manifests. Multi-role CLI execution
   still needs a verified deployment adapter for that topology.
   **Done when:** an interrupted deployment resumes one fenced operation, all
   selected roles report the same admitted bundle and composition, and searches
   find no executable per-role active-release path.
   **Verification:** CI fixtures for monolith and at least `api`, `admin_ssr`,
   and `worker`, including crash/retry, partial-wave, base-bundle retention,
   candidate-only no-predecessor cleanup/resume, and idempotency assertions.

6. **Expose the wizard only as a typed client.**
   Keep `/api/install/*` as a thin authenticated/setup-token-protected adapter
   with durable job/receipt reads. It may select a topology but may not define
   install sequencing or deployment policy locally.
   **Done when:** browser and CLI requests yield the same redacted plan and
   receipt semantics for an identical manifest.
   **Verification:** HTTP adapter tests and client contract fixtures.

## First production distribution scenario

- [x] Verify the production CLI apply path locally with a signed Content
  fixture and clean PostgreSQL: exact server artifact, 30 modules, 817 journal
  entries verified by the running server with migration disabled, Active role,
  administrator login, and matching durable deployment receipt. See
  [Content build evidence](../../../../docs/architecture/distribution-profiles.md#content-build-input).
- [ ] Repeat admission and first-install acceptance with a published Content
  bundle; verify plan, preflight, apply and status through the production CLI
  and setup HTTP paths. Include a durable interruption/recovery run.
- [x] Exercise a compatible Content update on disposable PostgreSQL with the
  stock CLI and node agent. Restore the post-update backup to a separate
  database, rehearse the retained artifact, reject a mismatched attestation,
  and record the correctly signed Recovery grant without dispatch.
  See [compatible update evidence](../../../../docs/architecture/distribution-profiles.md#compatible-content-update).
- [x] Prove a separately authorized, bounded Recovery stop dispatch at the
  owner boundary for the exact serving executor and incumbent PID. The
  Update path cannot consume the Recovery grant, and replay does not extend
  the window. Verified with SQLite guards and the Content PostgreSQL fixture.
- [x] Add an execution-only Recovery claim over mTLS and an explicit agent
  pre-stop check for the retained artifact, PID, listener and bounded deadline.
  Verified by the transport and agent suites, including loopback mTLS.
- [x] Bind the signed Recovery stop plan to the exact live PostgreSQL
  journal and recheck it on each initial or repeated dispatch request.
  In the disposable Content fixture, changing only one applied timestamp
  denied both requests without stopping the incumbent or advancing the
  observed release.
- [x] Use the journal and exact-process checks in the opted-in supervisor.
  The disposable Content fixture verified withdrawal of loopback ingress,
  clean exit of the exact PID and a one-use local exit record.
- [x] Record the exact exit with the owner over Recovery-only mTLS; a retry
  returns the same receipt and no stop or launch authority. The disposable
  Content fixture verified one durable record for the exact PID and dispatch,
  while the observed rollout stayed unchanged.
- [x] Verify separate signed authorization for paused Recovery launch against
  the durable exit receipt, exact retained artifact and still-matching journal.
  The Content fixture rejected the wrong exit and the Update command, then
  accepted an exact retry without dispatch, boot, or traffic.
- [x] Deliver Recovery launch over its execution-only RPC and verify the
  retained PID, image digest and matching owner boot acknowledgement. The
  disposable Content fixture used a retained image supporting the Recovery
  boot protocol and verified that the application listener, workers, and
  cutover were not started.
- [x] Add separate signed Recovery worker authorization for the confirmed
  retained PID. Update evidence and a PID that does not match the owner boot
  are refused. The grant is persisted without starting workers or opening
  an application listener.
- [x] Consume that grant once in the exact Recovery process and measure
  diagnostics-only readiness without migrating or exposing business routes.
  Browser-smoke's disabled Email degrades readiness by design; the healthy
  Content fixture uses a loopback TLS SMTP probe and requires `Ok` without
  opening GraphQL or login.
- [x] Record separate signed Recovery loopback authority for a fresh `Ok`
  observation tied to the exact retained process and consumed worker grant.
  Update and degraded readiness cannot enter this gate.
- [x] Consume that grant once on the exact Recovery process, without
  publishing ingress. Gate business requests on loopback and close the
  routes by the original deadline or on owner validation loss.
- [x] Record separate signed Recovery ingress authority for a distinct
  loopback address under the unchanged deadline of the consumed traffic
  decision. Update dispatch cannot enter this publication path.
- [x] Expose separate Recovery ingress claim and observation RPCs for the
  exact mTLS execution identity. Record only bounded historical evidence.
- [x] Wire the Recovery agent to claim, bind, probe and withdraw a
  temporary loopback bridge under the exact nonrenewable publication.
- [x] Inspect the exact live Recovery bridge and verify a separate signed
  cutover intent without writing a lease, moving a head or opening routes.
- [ ] Wire and observe the independently authorized traffic cutover with
  user data preserved. A registered
  grant, a dispatch receipt, or a fixture restart alone is not a rollback.
  Follow the
  [module release and rollback plan](../../../../docs/modules/module-release-rollback-plan.md).

Record the [developer quickstart scenario](../../rustok-cli/docs/implementation-plan.md#first-developer-scenario)
separately because it provisions a working tree for development.

## Non-goals

- Per-module physical schema exclusion from the globally composed migrator.
- Running Cargo, Docker, Kubernetes, or cloud SDK commands from this crate.
- A separate installer implementation in the server, web wizard, or `xtask`.
- Repeating migrations, seed, or admin provisioning for every distributed role.
- Building, deploying, observing, or rolling back an optional Next.js host.

## Verification

- `cargo test -p rustok-installer --quiet`
- `node scripts/generate/generate-cli-registry.mjs --check`
- focused CLI, HTTP adapter, and topology-fixture checks in CI

Long workspace compilation is intentionally deferred to CI.
