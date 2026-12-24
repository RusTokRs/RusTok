# Registry V2 clean contract without runtime-compat layer

- Date: 2026-04-19
- Status: Accepted

## Context

The registry/governance surface before clean-cutover contained several classes of problems:

- header-based actor model for live authority;
- string-based error classification;
- mixing of public contract and internal audit payload;
- filesystem-oriented artifact contract;
- legacy naming and runtime fallback that blurred the canonical principal-based read/write contract.

At the same time, the platform is still at an early stage, so maintaining runtime backward compatibility for the old registry payload shape provides no value, but increases the complexity of live code, UI, and agent context.

## Decision

1. For `Registry V2`, a **big-bang cleanup** is adopted:
   - live authority is built only from session-backed user bearer auth;
   - legacy actor/publisher headers are not supported;
   - the controller maps public errors only through typed `RegistryGovernanceError`;
   - runtime/admin do not maintain fallback for legacy `*_actor` and `stage/gate` keys.
2. Historical registry audit rows are normalized by **migration**, not by a runtime compatibility layer.
3. Principal-based naming (`owner`, `owner_principal`, `publisher`) is considered canonical for live code, read-side, and docs.
4. Registry artifacts live on a storage-backed contract without exposing the
   local filesystem path or the private object key to clients. **2026-12-24
   clarification:** the bounded private publish-bundle download uses only a
   live direct-user session and exact current owner/attachment evidence,
   verified through the host immediately before disclosure. Private source
   material is returned as a verified attachment, not a transferable storage
   bearer URL. The shared remote-runner credential authenticates runner
   control operations only; all current follow-up gates use owner evidence,
   so there is no generic runner download capability or download URL hint.
   Independent validation workers receive the exact owner-issued work item
   and read the corresponding verified storage object. A future remote gate
   must define a separately reviewed claim-bound delivery authority before
   exposing any download capability. This does not change generic storage
   signing for other owner-approved use cases.
5. **2026-12-24 read clarification:** exact publish-request status is private
   management data, not anonymous catalog metadata. GET and HEAD require a
   live direct-user session and management authority derived from the same
   owner snapshot as request revision, attachment, stage evidence and actions.
   Return private, non-cacheable status. Internal owner projections may be
   used without a browser actor but do not grant transport access. Registry
   catalog release, artifact, translation and detail lifecycle facts are read
   from one committed database snapshot per projection (PostgreSQL read-only
   repeatable read; SQLite transaction). This is read-point consistency, not
   a write fence; all mutations still require current owner CAS/authority.
   Marketplace list is metadata-only; detail may expose lifecycle only for an
   admitted live direct user matching the host credential scope. Module read
   privilege or an OAuth/grant-only context alone is not governance authority.
   A manager or currently bound owner sees slug lifecycle; an unbound exact
   request principal sees only that request's history, and a former publisher
   with retained release authority sees only that release's management facts,
   never private request or owner history. Forbidden/absent lifecycle is not
   proof of an unbound namespace. Actions use the same actor-aware request and
   release policy as commands. Candidate slugs bound registry catalog queries,
   so unrelated malformed releases cannot poison an otherwise valid detail.
6. **2026-12-24 preview and receipt clarification:** request-scoped dry-runs
   are authorized read-point decisions: live direct credential scope, exact
   current owner management/review, actor-visible action, and any supplied
   reviewed revision must agree. Approval also requires independent
   publication authority; staging and signature previews validate owner
   command shape and current origin/attachment, not actual external evidence.
   No preview writes or reserves an idempotency key. Publish creation and
   release yank/unyank retain stateless input-contract-only previews (no
   existence, namespace authority or release readiness assertion);
   OpenAPI describes conditional authentication. Owner-transfer preview
   requires current owner authority before a tenant target lookup; fresh live
   transfer likewise proves authority and reviewed revision before target IO,
   and exact historical replay never depends on the target's current active
   state. Actual writes settle under the existing owner lock and CAS.
   Target availability is a host read-point, not a cross-owner user-lifecycle
   transaction. Creation/enqueue success returns the original owner
   command identity and settled status; later lifecycle is a separate
   authorized GET, not retroactively substituted into a receipt.
7. **2026-12-24 decision result clarification:** live review and approval
   return the owner-issued original committed result and exact successor
   `resultingRequestRevision`, including on authorized exact replay. A
   successful rejection is an accepted governance command with request status
   `rejected`; current validation errors and capabilities belong to the
   separate authorized GET. Review/result ledger rows are immutable, unique
   per settled request revision, validated against the original transition,
   and read back before commit. Publication receipt requires the exact release
   and pinned approval witness; its result is the original reviewed successor.
   Migration 000350 rejects future conflicting receipt writes and identity
   rewrites, never repairs historic rows. Both Admin clients and CLI verify
   the original status and revision before treating a decision as settled.
   Missing/malformed/ambiguous historic evidence fails closed; later lifecycle
   movement does not rewrite a valid original receipt.
8. **2026-12-24 command receipt clarification:** migration 000351 protects
   create, yank/unyank, owner transfer, validation enqueue and stage report
   receipts, including exact effect, uniqueness and immutable history.
   New validation attempts always advance the request revision; current-job
   observations retain it. Old enqueue receipts never claim a revision
   that was not recorded. Live stage reports return their exact original
   status and successor; both admins validate known enqueue revisions, and
   the CLI validates stage-report successors. PostgreSQL runtime evidence
   remains pending.
9. Remaining `artifact_url` / `artifact_path` outside registry governance are allowed only as part of the build/release subsystem and are not considered registry compatibility obligations.

## Consequences

### Positives

- Reduces the volume of live code and agent context: there is no second old registry contract.
- Public/admin/runtime read the same typed payload shape.
- Errors and permissions are predictably mapped by type, not by string heuristics.
- Registry reset can be considered closed in terms of code, migrations, and docs, rather than as a perpetual transition.

### Trade-offs

- Pre-migration registry audit payload shape is no longer supported at runtime.
- Any old data must be brought in line by migration before the new runtime starts.
- If historical replay of the old payload shape is needed in the future, it must be a separate offline/import path, not a return of legacy fallback in live code.

## Closeout

Registry reset is considered closed for the registry surface in the following scope:

- RTK-001..RTK-010 are closed by code, migrations, and updated docs;
- runtime compatibility for legacy registry payload is intentionally not preserved;
- canonical rules for further development live in `docs/modules/module-authoring.md`, `docs/modules/manifest.md`, and related ADRs.
