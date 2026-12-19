# Scripts

This folder stores scripts that are specific to this crate/module.

Rules:
- Keep module-specific verification, migration, generation, or maintenance scripts here.
- Keep cross-platform orchestration scripts in the repository-level `scripts/` folder.
- When script behavior changes public/runtime contracts, update local docs and central docs accordingly.

## Opt-in formal verification

- `verify-agent-turn-limit.py` — verifies the current owner turn-limit function
  with pinned Verus and ordinary Rust, including negative controls. See the
  [pilot scope and instructions](../docs/README.md#opt-in-verus-turn-limit-pilot).
