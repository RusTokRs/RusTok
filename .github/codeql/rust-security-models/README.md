# Experimental Rust security models

This local, opt-in CodeQL model pack supplements the upstream Rust query
pack with narrowly scoped SeaORM 2.0.2 and SQLx 0.9.1 SQL text sinks.
It is not enabled in the scheduled workflow and is not a Doctor dependency.
The exact upstream library version is deliberately pinned because Rust
model APIs are still evolving.

The SeaORM entries target SQL text passed to
`ConnectionTrait::execute_unprepared`, `Statement::from_string`, and
`Statement::from_sql_and_values`, not the receiver or separately bound
values. The SQLx entry targets the payload of `AssertSqlSafe` passed
to `sqlx::query` (the assertion does not sanitize its contents).
Other SQLx query entry points are not extended without matching controls.
The models neither mark ordinary values as untrusted nor treat an
unresolved sanitizer as safe. They do not establish general coverage of
helper-produced SQL, especially borrowed arguments across call boundaries,
or authorization policy.

For the query test, use the independent static-only fixtures and the
pinned CodeQL bundle described in the
[Doctor implementation plan](../../../crates/utils/rustok-doctor/docs/implementation-plan.md#d073-isolate-helper-transfer-and-statement-sql-text--2026-12-24).
With a database extracted from that fixture, pass
`--additional-packs=.github/codeql --model-packs=rustokrs/rust-security-models@0.0.2`
to `codeql database analyze` and explicitly select the upstream
`SqlInjection.ql` query. Use the standalone CLI on RusToK itself only
after verifying the applicable license entitlement. Do not upload the
synthetic findings or treat a clean result as a security proof.

Adoption in GitHub code scanning remains conditional on real owner
coverage, safe controls, tool compatibility and resource evidence.
