# Scripts tests

Local smoke/contract tests for operational scripts.

## Running

```bash
python scripts/ci/test_check_dependabot_directories.py
python scripts/tests/test_digital_keys_pilot.py
python scripts/tests/test_kms_publication_sandbox_fixture.py
python scripts/tests/test_settings_recovery_kms_fixture.py
scripts/tests/check_lifecycle_runbook_doc_links_test.sh
scripts/tests/auth_release_gate_test.sh
scripts/tests/page_builder_fba_verify_test.sh
```

## Rules

- Tests must use isolated fixture directories (`mktemp`/`tempfile`) and must not depend on the current repository state.
- For new verify scripts, first add a smoke test with a positive and negative scenario.
