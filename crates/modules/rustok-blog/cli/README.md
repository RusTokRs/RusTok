# RusToK Blog CLI

Operational command adapters for the Blog module.

## Responsibilities

- Parse Blog maintenance commands through the shared CLI runtime.
- Invoke Blog post, preview token and comment-count reconciliation owner services.
- Emit structured command results and support `--dry-run`.

## Interactions

Scheduled publication uses the host Events publisher when supplied. A standalone
CLI uses the admitted PostgreSQL journal when present and local Outbox before
journal initialization. Count reconciliation requires the host-composed Comments
owner port; it never reads Comments-owned tables. Dry runs do not mutate Blog or
Comments state.

UUID option aliases in programmatically supplied requests must identify the same
UUID when both spellings are present (`tenant_id` / `tenant-id`,
`after_post_id` / `after-post-id`). Invalid or conflicting values are rejected
before runtime admission, including on dry runs.

## Publish scheduled posts

Write invocations require `SharedScheduledPublishAdmission` from host composition.
The selected CLI distribution attaches the canonical compiled registry and
Modules transaction authority. The serving composition is read only from its
locked database snapshot; the local package tree supplies co-requisite
metadata. Set `RUSTOK_MODULES_MANIFEST` to the deployment's manifest path when
running outside the build workspace. A mismatched registry, missing package
metadata, or unavailable serving composition fails closed. Dry-run still counts
due drafts without writing. Host-integrated callers retain their supplied
transaction admission capability.

`blog publish-scheduled` reports confirmed committed IDs in
`published_post_ids`, `published_count`, the actual number of attempted tenant
passes in `processed_tenants`, and `unconfirmed_attempts`. A scan or
transaction-admission failure stops the pass and sets `interruption` without
discarding previously committed IDs. Either kind of incomplete result has
exit code 1; a fully confirmed pass has exit code 0. The same command can be
run again: already-published drafts are not republished. The `--limit` is a
shared attempt budget across tenants, including unsuccessful attempts (default
100, maximum 200). For a resumable sweep, persist the returned `next_cursor` string, even on exit
code 1, and pass it back unchanged as `--cursor '<token>'` on the next invocation.
It resumes at the indicated tenant and after the last attempted scheduled post.
A null cursor ends the sweep; begin a new sweep without a cursor to retry
failed or newly due posts. The cursor is a caller-retained fairness hint, not
an acknowledgement or lease. Every continuation must retain the original scope: keep the same `--tenant-id`
for a tenant sweep, or omit it again for an all-tenant sweep. `--dry-run` does
not accept cursors. Without retaining the cursor, standalone
invocations still start discovery from the beginning.

## Cleanup expired preview tokens

`blog cleanup-tokens` applies one deletion budget across all selected tenants
(default 100, maximum 1000), splitting it into owner-bounded batches (currently
500). Short batches end the current tenant's best-effort pass. On interruption
the command exits with code 1 and retains the confirmed `deleted_count` from
earlier batches plus an `interruption` description. A failed batch's outcome
may be unknown; the count includes only acknowledged deletions. A repeat is
safe because already deleted tokens no longer match. Dry-run counts all expired
tokens without deletion; it is not a promise that a concurrent write pass will
delete the same rows.

## Reconcile persisted comment counts

Run a dry-run page for each tenant first:

```bash
blog reconcile-comment-counts --tenant-id <tenant-uuid> --dry-run
```

Review the returned `changes` entries (post ID, previous count and
authoritative count), then run without `--dry-run` to apply the repairs. The
dry-run is a read-only estimate; concurrent comments can change before apply,
while the write pass rechecks the per-post projection revision under lock. If
`next_after_post_id` is non-null, continue with
`--after-post-id <cursor>` until a page returns a null cursor. The default
and maximum page size are 100 posts. The command requires the host-composed
Comments owner port and fails closed if it is unavailable.

## Source layout

- [`src/lib.rs`](src/lib.rs) exposes the provider factory and public command options.
- [`src/provider.rs`](src/provider.rs) declares and dispatches the `blog` commands.
- [`src/commands/`](src/commands/) contains one adapter per operation and the
  shared option parsing for tenant IDs and batch limits.
- `blog reconcile-comment-counts` repairs persisted public comment counts through
  the host-composed Comments owner port, in bounded tenant-scoped cursor pages.
- [`src/runtime.rs`](src/runtime.rs) resolves the database, event bus and host-composed
  Comments owner port for the owner service calls.
- [`src/tests/`](src/tests/) covers the public contract, option parsing and
  dispatch through the provider factory.

`cargo xtask module lint blog` includes the shared `--cli` layout check. Run
`cargo test -p rustok-blog-cli --lib` to verify the adapter contract.

## Documentation
- [CRATE_API.md](CRATE_API.md)

See the [Blog documentation](../docs/README.md) and the [module documentation map](../../../../docs/modules/_index.md).

