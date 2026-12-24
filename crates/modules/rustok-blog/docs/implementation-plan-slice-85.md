# rustok-blog implementation plan — slice 85 continuation

Status: source_verified_no_compile / source-ready / maintainer execution pending.
Compile policy: not_run_by_request. Runtime status: not_run.
Tests, Cargo, formatting, and CI were not run by the implementation agent; no runtime result is claimed.

## Retained source contract

- drops the first audited replacement commit response
- PostgreSQL emits `ReadyForQuery`
- production store execute its real bounded reconciliation path
- Exact-pair recovery scenario
- Third-state fail-stop scenario
- Unreadable retry-exhaustion scenario
- Worker-response disconnect boundary
- Status: `source_verified_no_compile`
- intentionally not compiled or executed

## Fixture ownership follow-up (2026-12-24)

This is a fixture-only migration; the retained source packet above remains
historical evidence and the worker-response disconnect boundary remains open.
No production fault constructor, injected mock, or change to reconciliation
behavior is introduced.

- The three parent scenarios require an explicit disposable
  `RUSTOK_MIGRATION_SMOKE_ADMIN_URL`; `with_postgres_database` exclusively owns
  the database and registered primary pool. No pre-drop or localhost fallback.
- Generation-one bootstrap and real audited replacement each run in a registered
  direct subprocess. Bootstrap uses the direct database URL and must exit
  successfully before the fault proxy starts. This prevents the production
  synchronous store's unjoined worker thread from escaping the parent fixture.
  Both processes are reaped even on timeout, panic or cancellation; uncertain
  reaping retains the owned database for recovery.
- The proxy listener, connection futures and both directions of each relay are
  scoped to the child wait, with no background sockets/tasks. The proxy must
  confirm the actual acknowledgement fault at ReadyForQuery; intentional
  post-fault socket disconnects are permitted, protocol and mutation failures
  propagate. All three original state/outbox and exit-status checks remain.
- On Unix, both fail-stop scenarios still require SIGABRT; actual signal
  observation on the new fixture remains pending.

Three additional non-ignored proxy-only regressions verify that cancellation
closes both halves of multiple active connections, malformed startup packets
fail rather than disappear, and truncated headers are not clean EOF. None
runs the production store or requires a database; the server test target
still requires a server test build.

Maintainer verification on disposable PostgreSQL (exactly three parent cases,
not the subprocess entry point):

```bash
node scripts/verify/verify-blog-comments-tcp-delegation-schedule-audit-postgres-faults.mjs
cargo test --locked -p rustok-server --test blog_comments_schedule_audit_postgres_faults \
  proxy_ -- --test-threads=1
cargo test --locked -p rustok-server --test blog_comments_schedule_audit_postgres_faults \
  commit_ack_loss_ -- --ignored --nocapture --test-threads=1
```

Pinned formatting and source-contract verification are scoped static checks;
no new PostgreSQL, proxy or subprocess runtime result is claimed until the
maintainer executes the targeted owner scenarios.
