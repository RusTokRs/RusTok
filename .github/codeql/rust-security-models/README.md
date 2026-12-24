# Experimental Rust security models

This local, opt-in CodeQL model pack supplements the upstream Rust query
pack with a narrowly scoped SeaORM 2.0.2 raw SQL sink. It is not enabled
in the scheduled workflow and is not a Doctor dependency. The exact
upstream library version is deliberately pinned because Rust model APIs
are still evolving.

The sink targets the SQL text argument of
`ConnectionTrait::execute_unprepared`, not the receiver or bound values.
The model neither marks ordinary values as untrusted nor treats an
unresolved sanitizer as safe. It does not establish coverage of
`Statement` constructors, helper-produced SQL, SQLx wrappers, or
authorization policy.

For the query test, use the independent, static-only fixture and the
pinned CodeQL bundle described in the
[Doctor implementation plan](../../../crates/utils/rustok-doctor/docs/implementation-plan.md#d073-sql-injection-comparison-on-actual-framework-versions--2026-12-24).
With a database extracted from that fixture, pass
`--additional-packs=.github/codeql --model-packs=rustokrs/rust-security-models@0.0.1`
to `codeql database analyze` and explicitly select the upstream
`SqlInjection.ql` query. Use the standalone CLI on RusToK itself only
after verifying the applicable license entitlement. Do not upload the
synthetic findings or treat a clean result as a security proof.

Adoption in GitHub code scanning remains conditional on real owner
coverage, safe controls, tool compatibility and resource evidence.
