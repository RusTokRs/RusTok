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
PostgreSQL connection is mocked: it does not prove document persistence, live
audience admission, or installation by the ordinary server.
