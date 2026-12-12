# Select Leptos module packages at build time

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-modules` (composition), `rustok-build` (build plan), Leptos hosts (UI package wiring)
- Supersedes: None
- Superseded by: None
- Extends: [Module composition is the manifest](./2026-11-12-module-composition-is-the-manifest.md)

## Context

Filtering only the generated sidebar hides a module without excluding its UI
from the binary. Install and uninstall need a build-time package boundary.

## Decision

The deployment composition snapshot selects installed modules. Tenant enablement
is a separate runtime decision and must not change the compiled package graph.
Leptos hosts expose explicit Cargo features for removable module UI packages.
Rendering-mode features (`csr`, `hydrate`, `ssr`) configure a selected package
without selecting it. The distribution build must select the module features before
Cargo resolves dependencies; a `build.rs` registry filter alone is not removal.

## Sources of truth and ownership

The composition owner selects installed modules. Host Cargo manifests own
package edges; the build owner derives the profile from the candidate snapshot.

## Invariants

Module-owned dependencies remain Cargo edges. Packages used by another selected
module or by the host remain reachable. Source files, stored tenant data and
registry entries remain untouched. This does not authorize uninstalling separately
selected platform modules when their dependent is removed. Reinstall selects the
same package features again.

## Non-goals

This decision does not remove source files or stored tenant data and does not
change Next.js package composition.

## Context dimensions

Package selection is platform-wide for the built deployment. Tenant enablement
and operator access are runtime policy; user, locale, and channel state do not
select Cargo packages.

## Events and projections

The build job and its handoff describe a candidate, not an installed-state
projection. The admin menu continues to reflect the serving composition and
runtime policy.

## Migration and cutover

Blog, Forum, and Forms are managed without changing the existing standard
full-profile selections. Extend snapshot-derived server and Leptos
features to the remaining hardwired packages as their edges are made optional.
The generated registry and the Cargo graph must agree for each build mode.
A retained schema feature is not installed module membership. Keep migrations
inside their owner package; use package features rather than independent migration
crates for these owners. Verify enabled features, not mere package presence, when
schema history is retained after uninstall.

The Blog runtime, Leptos admin, and Leptos storefront follow the same build
selection. The installer uses the same Blog-owned recipe through the
`migrations` feature of the `rustok-blog` owner package. The default `server`
feature includes that recipe; the installer disables default features. AI remains selected without
Blog; only its Blog draft handler is omitted. A persisted Blog draft task
fails before provider execution when the owner is absent, rather than falling
back to generic AI execution. Starter import likewise selects its Blog
writer only with Blog. Its historical `taxonomy` block currently seeds Blog
categories, so that block is rejected before writes in a custom blueprint
when Blog is absent; the built-in server blueprint omits both seed sections.

The Forum runtime and both Leptos UI packages follow the same build selection.
The shared installer inventory uses the `migrations` feature of `rustok-forum`
with the same migration identities, ordering, and safety metadata, without enabling
its `server` feature. In particular,
uninstall never rolls back the migration journal or removes stored Forum data.
The server selects the Starter Blueprint Forum driver with `mod-forum`;
a custom blueprint targeting an absent Forum is rejected before any writes,
and the built-in server blueprint omits the unavailable Forum seed section. A composition with only Blog or only Forum still installs the shared route
resolver for the remaining owner. Redirects to an absent owner do not query
that owner's tables.

Forms is admin-only. Its deployment selection controls `mod-forms`,
`ui-forms`, and the storefront's `forms-intake` capability rather than a
storefront UI package. Email remains independently installed. With no Forms
intake, Page Builder rejects new Forms-provider publications and existing
dynamic renders do not emit a browser submission form. The installer
includes the original Forms migration through the `migrations` feature of
`rustok-forms`, without enabling `server`.
Previously published static HTML is not rewritten by a build.

The build plan persists explicit feature selections so executing a queued plan
cannot silently reenable Blog or Forum through Cargo or Trunk defaults.
Legacy persisted plans retain their previous defaults when these fields are missing. The interim
pilot preserves other module selections; it is not evidence that every package
can already be removed. Embedded admin assets must be generated before compiling
the server that embeds them.

The native embedded release scripts use the same staged
`RUSTOK_MODULES_MANIFEST` for the admin browser build and server build. The
release feature resolver validates that file. It derives hydration and optional
Leptos packages through the same selector as the queued build plan. The server
starts from the exact declared defaults, omits the corresponding managed module
features when absent, and preserves unrelated release surfaces. An absent
explicit snapshot is an error; an unspecified snapshot uses the repository
composition. The server Docker builder accepts a context-relative snapshot
with its `RUSTOK_MODULES_MANIFEST` build argument. These build paths do not
admit or activate a release.

The currently serving manifest must continue to match the currently serving
binary. A proposed incompatible manifest may be used for a build plan, but must
not be switched into the active runtime by bypassing serving-registry validation.
Admission, compilation and atomic release activation are different boundaries.

For the managed membership pilot, preflight validates the serving manifest
against the actual serving registry and checks the proposed target against the
same server feature selection used by the build plan. An absent target slug
with a retained `mod-*` feature, an optional native runtime entry without a
selected feature, or a non-server build package rejects the preview and
mutation before build enqueue. This implements the manifest/feature drift
contract for candidate inputs without comparing the target to the old binary
or pretending that direct feature selection proves transitive package removal.

## Data, transaction, and concurrency boundary

The managed native Install/Uninstall commands request candidate compilation only. The
composition owner guards the base revision, canonicalizes the target, and
atomically stores the queued build and idempotent request receipt without
replacing the active state. A candidate `platform_candidate:<base revision>`
build's `manifest_revision` is the active revision observed at admission, not a
new serving revision. Its manifest snapshot and build hash identify the target.
Queued, failed, and successful compilation leave the live selection unchanged.
The deployed release must separately prove artifact identity, readiness, and a
current base revision before activation. A local executor success does not
constitute that proof. This pilot does not alter other native lifecycle commands.

Native Install and Upgrade accept an explicit exact version only when the
selected package declares it. A version label in the composition is not
evidence of another package revision and must not be used to queue a build
for that revision. Reject unavailable versions before mutating composition or
enqueueing; real source selection and release admission remain separate.

## Failure semantics

New candidate jobs bind the active base revision and canonical base manifest
hash to the canonical target manifest hash, deployment profile, and exact
execution plan. The owner checks the base inside the queue transaction; the
executor checks the target and plan before running a command. Old unbound
candidate jobs must be re-requested. Re-request previously queued candidates
if the exact plan changes with a new builder; never substitute a new plan. A completed local build can export these
identities via `core rebuild --handoff --build_id <uuid>` without running any
command or exposing the manifest in CLI output. This handoff is an input to
release preparation, not a signed build receipt. It carries neither a deployed
artifact digest nor permission to change the active composition.

For release preparation, `core rebuild --build-id <uuid> --release-input
<new-file>` exports a queued, running, or successfully compiled candidate as the same
TOML materialized by local compilation. It returns the build binding and the
exact file SHA-256; those are separate from the canonical JSON manifest hash.
With `RUSTOK_MODULES_MANIFEST_SHA256` supplied from that receipt, the embedded
release builder requires an explicit snapshot, freezes the bytes, and verifies
their digest before feature selection or any build commands. An absent digest
continues to mean an ordinary, non-candidate release input. The digest is an
integrity check, not authorization or proof that the serving base is current.
The trusted signed-build owner must still admit the candidate and bind the
verified input to its CAS source and artifact evidence.

The build owner now exports a separate, data-only source CAS overlay. Its
two files bind the checked candidate input and exact manifest bytes to the
supplied platform code archive digest; the export does not assert that the
code archive is reviewed. Reopening the overlay requires an independently
selected binding and content digest and rejects a different candidate, source
digest, or manifest. The local CLI derives the expected candidate from the
durable build record and can stage an exact manifest without claiming the job.
The overlay does not contain a Cargo workspace and is not accepted as a
replacement for the trusted platform code archive. Admission must bind both
CAS digests and validate the currently serving base under the owner fence.

Before signing, the Modules owner now has a durable native candidate intake.
A host authorizer must approve the platform principal and independently
establish that the exact code digest was reviewed. Intake compares the
overlay against the validated queued candidate, then re-reads both the
serving revision/hash and the immutable build under the admission transaction.
The write permanently binds the code and overlay digests to that build. An
exact retry reuses the record only while the base is current; conflicting
identity reuse is rejected. PostgreSQL and SQLite reject inserts against a
stale serving base and forbid replacing admitted inputs.

Native intake is deliberately separate from promoted-module work claims.
An authorized preparation reader now rechecks the serving base and durable
build, then verifies the exact CAS overlay. The worker's separate preparation
entrypoint materializes the pinned code archive and candidate TOML without
changing the archive's default manifest. The Modules owner issues a separate
native work lease by admitted build ID. It authenticates the worker and
rechecks the serving base and build after verifying the CAS, then serializes
an initial 15-minute lease against the intake record using database time.
An exact active claim retry returns the same token and its current deadline.
The same authenticated worker can renew the current lease before expiration
using its token and observed deadline. Each extension is appended 15 minutes
from database time; replay of the same extension does not extend it again.
Renewal rechecks the serving base and build. An expired or superseded request
cannot be renewed or reused, but a new request can claim after the effective
deadline. Lease and renewal history are append-only. The lease is not a
completion or signing permit.
The production host adapter, lease-consuming executor and publisher, and
release activation with exact role-bundle evidence remain open.

The static publisher signs an OCI root whose configuration binds the trusted
platform CAS source, generated distribution manifest bytes, and validated test
payload. Native candidate preparation provides the pinned manifest and plan;
the claim-consuming pipeline must still build the exact Leptos feature
selection and bind that execution into its provenance.
The static publisher's generated distribution manifest is not the native candidate's target
snapshot. Release admission and rollout must not infer the target from
these digests or accept the local handoff as evidence that the trusted worker
compiled it.

## Alternatives considered

Relying only on the generated registry leaves the packages selected.
Deleting source on uninstall would break reproducible builds and shared users.
Changing the active manifest before the binary is ready would break runtime
registry validation.

## Verification

Verify removal and reinstall with `cargo tree` (including transitive paths) and
scoped checks with and without the managed module. Run the
[Forum package-selection gate](../scripts/verify/verify-leptos-forum-package-selection.sh)
with the repository-pinned Cargo. It checks both embedded and standalone Leptos
package edges and verifies retained Blog and Taxonomy dependencies. Verify read-only handoff replay, rejection
of stale or altered build inputs, and eventually release readiness and an
install/uninstall cycle through the deployment owner.

## Consequences

The Leptos package boundary can be exercised without deleting files or changing
tenant enablement. Serving activation remains a separate verified transition.
