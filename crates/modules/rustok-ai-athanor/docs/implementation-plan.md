# Dedicated Athanor build

[Decision](../../../../DECISIONS/2026-12-12-standalone-athanor-build.md)
and [delivery plan](../../../../docs/modules/module-presets-plan.md#standalone-athanor-build).

- [x] Separate Cargo workspace, lock and dependency pins. The platform does
  not resolve the viewer or its upstream dependencies.
- [x] Export an interactive local graph from an indexed project without
  importing the viewer into a platform admin or storefront.
- [x] Keep the optional RAG API isolated. Preserve existing project and
  tenant identities and reject unsupported vector searches.
- [x] Connect the local `--context` command to the AI coordinator through
  its retrieval port. Exercise the real executable and the JSONL store.
  Keep graph export independent and the platform dependency graph unchanged.
- [ ] Verify the optional SurrealDB backend on an operator-provided project
  before claiming runtime support for that configuration.

## Verification

Run these commands inside `crates/modules/rustok-ai-athanor`.

```sh
cargo test --locked -p rustok-ai-athanor --lib --test graph --test context
cargo test --locked -p rustok-ai-athanor --features rag --lib --test graph --test context
cargo tree --locked -p rustok-ai-athanor -e normal,build
cargo tree --locked -p rustok-ai-athanor --features rag -e normal,build
```

Run `python3 scripts/architecture_dependency_guard.py` from the repository
root. The root lock and every normal module manifest must be free of the
tool. The default viewer graph must be free of `rustok-ai`. The dedicated
workspace is the only target allowed to resolve the upstream Git revision.

The operator surface uses the upstream interactive graph. FFA host routes
and a platform FBA runtime owner are inapplicable. The optional retrieval
adapter remains a consumer of published AI contracts.
