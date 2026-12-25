# Forum moderation lost-response PostgreSQL contract

Status: **supervised / targeted CI evidence pending**

## Scope

`crates/modules/rustok-distribution/tests/forum_moderation_lost_response_postgres.rs` is a real cross-owner PostgreSQL integration target for the response-loss window between Forum domain application and Moderation finalization.

The target is compiled only with both `rustok-distribution/mod-forum` and `rustok-distribution/mod-moderation`. Those dependencies already exist in the distribution feature graph, so this evidence adds no new crate dependency and no Cargo lockfile change.

It runs the production Outbox, Taxonomy, Forum and Moderation migrations in one exclusively owned PostgreSQL database. The Forum side uses the real `ReplyService`, real moderation subject revision triggers, real `ForumModerationSubjectAdapterFactory::reply()`, real `owner_operation_receipts`, real Forum counters/events and a real `Hidden` reply mutation. The Moderation side uses the real report/case/decision/application-operation owner and the ordinary one-attempt dispatcher.

## Lost-response scenario

The test creates a category and topic through the real Forum services using the native Taxonomy port, then creates one approved Forum reply through the real ReplyService and records its current Forum moderation subject revision. It confirms no prior status-change event before applying the decision. Moderation then creates an immutable `Hide + SetVisibility(Hidden)` decision against that exact revision.

The first producer call intentionally bypasses only the **Moderation finalizer**, not either owner:

1. the real Forum adapter receives the exact immutable Moderation application command with `PortContext.idempotency_key = decision UUID`;
2. Forum locks the active reply/revision, applies `Approved -> Hidden`, adjusts topic/category/user reply counts, emits the canonical `forum.reply.status_changed` event, advances the dedicated moderation revision and completes the Forum owner-operation receipt in the same serializable transaction;
3. the returned `ModerationDecisionApplication` is deliberately discarded as though the response was lost before Moderation could record it;
4. Moderation therefore still has a `pending` application operation and `decided` case even though Forum has already committed the effect.

The test then invokes the ordinary `ModerationService::dispatch_application_operation_once` with the same real Forum adapter registered under its exact key. At that point the immutable reviewed revision is intentionally stale in Forum because the first application advanced it. The second adapter call can succeed only if `owner_operation_receipts` returns the completed response **before** the adapter reaches its subject-revision fence.

## Assertions

A passing run proves all of the following on real PostgreSQL storage:

- the first Forum application advances the reply moderation revision and changes the reply to `hidden`;
- topic/category/user public reply counters move from one to zero exactly once;
- exactly one `forum.reply.status_changed` outbox event exists after the first application and still exactly one exists after the dispatcher retry;
- exactly one completed Forum owner-operation receipt exists under owner `forum`, operation `apply_moderation_decision`, and idempotency key equal to the immutable decision UUID;
- before retry, Moderation remains `pending`/`decided`, reproducing the cross-owner response-loss window rather than pre-finalizing the operation;
- the dispatcher retry ends `applied` and closes the Moderation case even though Forum's live subject revision is now newer than the immutable reviewed revision;
- Forum reply status, counters and moderation revision do not change on replay, proving the producer mutation was not executed twice.

This is the real producer receipt evidence intentionally left open by the earlier dispatcher test double. It verifies the exact receipt-first behavior required for retry after a lost response.

## Database isolation

The test requires an explicitly disposable PostgreSQL admin URL via
`RUSTOK_FORUM_TEST_DATABASE_URL` or, if absent, `RUSTOK_MODERATION_TEST_DATABASE_URL`.
It never falls back to the generic database configuration. The real case is
ignored by default; explicitly selecting it without a valid owner URL fails.
The ordinary admission test covers missing, invalid and valid explicit URLs.

The shared `rustok-test-utils` supervisor creates a unique physical database
from pristine `template0`, registers both independent single-session pools,
and closes them before removing the owned database, including on error,
panic and cancellation. The owner uses only its minimal platform identity
prerequisites (tenants and users), the Flex cache-generation prerequisite,
and the actual owner migrations. Both owners intentionally share the same
isolated database because this contract exercises the existing native
transaction and producer receipt boundary.

## Scoped verification

```bash
RUSTOK_FORUM_TEST_DATABASE_URL=postgres://... \
  cargo test --locked -p rustok-distribution --no-default-features \
  --features mod-forum,mod-moderation \
  --test forum_moderation_lost_response_postgres -- --include-ignored

node scripts/verify/verify-forum-moderation-lost-response-postgres.mjs
node --test scripts/verify/verify-forum-moderation-lost-response-postgres.test.mjs
```

The separate Forum/Moderation CI job requires both exact passing receipt
cases plus the native Forum Category binding scenario in this same target,
and
does not select the Distribution Product/Inventory/Marketplace suite or
link a full stock server. The native Category case uses another owned database with the same actual
migrations and native Taxonomy port. It verifies insertion shift, complete
sibling reorder, move to the root, independent-session locale fallback and
the exact Taxonomy-owned hierarchy row, with cross-tenant read denial. The
separate scheduled binding workflow runs this exact test rather than the
retired Forum-side binding seam target.

Distribution's existing dev-only mock fallback feature remains available to
its other tests; the actual Outbox writers in this test assert that
transactional writes are supported and therefore do not enter that fallback.
The first focused CI run compiled the test, verified admission, and failed
before the business scenario because the old raw seed inserted the retired
Forum category `position` column. Seed categories and topics through their
current native owner services; only platform identity rows are inserted
directly. The corrected runtime run must still verify the complete replay.
The full runtime evidence remains separate.
