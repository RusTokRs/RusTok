# Scripts

This folder stores scripts that are specific to this crate/module.

Rules:
- Keep module-specific verification, migration, generation, or maintenance scripts here.
- Keep cross-platform orchestration scripts in the repository-level `scripts/` folder.
- When script behavior changes public/runtime contracts, update local docs and central docs accordingly.

## External native projection smoke test

From the repository root, run:

```bash
bash crates/modules/rustok-search/scripts/smoke-external-native-source.sh
```

The script builds a separate Cargo workspace. Its supplier does not depend on
the Search engine, but the current embedded contract still requires Core and
SeaORM. The isolated workspace also mirrors the platform Fluent Cargo patches
required by the transitive i18n implementation. The probe uses the real module registry and Search listener to check
registration, reindex event routing, and duplicate-source rejection. Its
PostgreSQL connection is mocked in the default run.

To exercise real projection persistence and public Search execution, pass an
isolated PostgreSQL database with `pg_trgm` available and a role permitted to
create and drop a private test schema:

```bash
RUSTOK_SEARCH_TEST_DATABASE_URL=postgresql://localhost/rustok_search_test \
  bash crates/modules/rustok-search/scripts/smoke-external-native-source.sh --postgres
```

The fixture applies Search migrations, publishes and unpublishes owner records,
replays the same reindex events, and queries the production audience-aware
executor. Settings and Channel use scoped test implementations of the host
ports; the owner publication state and Search data are both read from real
PostgreSQL. This is not an ordinary server install or full deployment test.
