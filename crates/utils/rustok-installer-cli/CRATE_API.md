# CRATE_API: rustok-installer-cli

## 1. Architectural Role & Boundary Enforcement

`rustok-installer-cli` is the command adapter connecting the RusToK CLI framework (`rustok-cli-core`) to installer domain services (`rustok-installer`, `rustok-starter`, `rustok-installer-persistence`):
- **Terminal Adapter Only:** Owns command line option extraction, input validation, and result formatting. Contains zero custom installation state machine or database persistence logic.
- **Fail-Closed Execution:** Rejects production runs for developer-only workflows (e.g. `seed apply`). Requires explicit `--root` and cryptographically verified base-distribution receipts for install workflows.
- **Provider Seam:** Dispatches commands through `InstallerCommandProvider` implementing the canonical `CommandProvider` trait from `rustok-cli-core`.

---

## 2. Public Types & Data Structures

- `InstallerCommandProvider`: Command provider struct encapsulating `RuntimeComposition`.
  - Methods:
    - `pub fn new(runtime: RuntimeComposition) -> Self`: Constructs the provider with a runtime handle.
    - `pub fn runtime(&self) -> &RuntimeComposition`: Accesses the composed runtime.
  - Trait Implementations:
    - `CommandProvider`: Exposes command descriptors and asynchronous execution.
    - `Debug`: Manual formatting displaying non-exhaustive struct details.
- `command_provider(runtime: &RuntimeComposition) -> Box<dyn CommandProvider>`:
  - Canonical factory function for registering installer CLI commands into `rustok-cli`.

---

## 3. Public Ports, Operations & Error Contracts

### Exposed Commands

1. **`seed apply` (with `--dry-run`):**
   - Options: `--environment` (required: `local`, `demo`, `test`; `production` is strictly rejected), `--profile` (`none`, `minimal`, `dev`), `--password` (or `SEED_ADMIN_PASSWORD`), `--demo-customer-password`, `--tenant_name`, `--tenant_slug`, `--starter`.
   - Behavior: Validates and runs seed profile; imports optional starter blueprint. In dry-run mode, validates configuration without database mutations.

2. **`starter import` (with `--dry-run`):**
   - Options: `--tenant_slug`, `--blueprint` / `--starter` (e.g. `default`), `--file` (custom JSON blueprint path).
   - Behavior: Validates and imports blueprint into an existing tenant.

3. **`install plan`:**
   - Options: `--root`, `--database_url` or `--database_secret_ref`, `--admin_password` or `--admin_password_ref`, `--base-distribution-receipt`, `--base-distribution-public-key`.
   - Behavior: Rejects unknown/positional/missing-value options and mutually exclusive plaintext/reference credentials, applies the shared admitted module-selection gate and verifies the signed receipt's executable composition and requested topology. Renders the redacted plan without database access.

4. **`install preflight`:**
   - Behavior: Evaluates preflight policy checks (e.g. database engine, secret mode, topology) and reports diagnostic issues without modifying state.
   - Exit status: 0 when policy passes, 1 when the evaluation rejects the plan. Both outcomes retain the redacted report.

5. **`install apply` (with `--dry-run`):**
   - Options: Same as `install plan` plus `--lock-owner`, `--lock-ttl-secs`, `--pg-admin-url`.
   - Behavior: Executes the complete installer state machine through `rustok-installer`. Dry-run validates apply-only execution options (including lock TTL), evaluates the same preflight gate and returns the redacted report without target mutations. Its exit 0 is preview completion; inspect `passed` for admissibility. A real apply with a composed adapter returns the same report and exit 1 on preflight refusal; an unconfigured adapter still fails before target resolution. After executor admission, failure returns exit 1 with a redacted `CommandOutcome` containing `code`, `requested_session_id`, `requires_recovery`, and `next_action`. The requested ID is not proof of a durable session.

6. **`install update-stage`:**
   - Options: An absolute installed `--root` and a local `--database-secret-ref`.
   - Behavior: Uses host-provisioned trust, operations tools and an independently signed
     update preparation to queue the exact candidate. The receipt is Preparing,
     never an activation, migration or stop authorization.

7. **`install update-drain-plan` / `install update-maintenance`:**
   - Inspect the current exact drain plan without mutation, or register one
     independently signed, time-bounded maintenance decision. The CLI does
     not stop the process and cannot acknowledge its exit.
   - `install recovery-drain-plan` and `install recovery-maintenance` are the
     equivalent inspection and approval surfaces for an already prepared
     retained target. They require separate Recovery evidence; neither can
     dispatch a process stop.

8. **`install update-launch-plan` / `install update-launch`:**
   - After the exact stop is recorded, inspect the launch plan or submit a
     separate signed launch decision. Launch prints a local JSON handoff for
     the supervisor; it does not grant worker admission.

9. **`install update-worker-plan` / `install update-workers`:**
   - Read the confirmed PID and the current owner plan, or record one
     separately signed one-use worker decision. The JSON handoff is not
     proof of consumption, readiness, traffic admission, or activation.

10. **`install update-traffic-plan` / `install update-traffic`:**
   - Read the exact live owner plan, or store a separately signed short
     private loopback window and return its handoff. Neither command
     publishes ingress or sets Active.

11. **`install update-ingress-plan` / `install update-ingress`:**
   - Inspect the consumed local traffic plan, or register one signed
     publication for an exact distinct loopback port. The handoff is not
     a binding, a renewal, or an activation.

12. **`install update-serving-plan` / `install update-serving`:**
   - Inspect the exact current ingress receipt and executor, or register
     one independently signed renewable horizon and return its first
     lease handoff. This does not activate the rollout.

13. **`install update-activate-plan` / `install update-activate`:**
   - Read a current, continuity-aware successor plan or commit the
     independently signed exact activation. A renewed lease is required;
     activation is not inferred from serving approval or readiness alone.
     The activation receipt is not a normal installer session receipt.

14. **`install status`:**
   - Options: Optional `--session-id <non-nil UUID>`; no positional or unknown options.
   - Behavior: Read exactly that session and its receipt metadata from the configured runtime database; without the option read latest. Project only typed status, identities, timestamps, attempt generation, presence flags and receipt step/outcome/checksum. Do not expose the persisted plan, lock owner, raw error or receipt diagnostics.
   - Exit status: 0 for a collected observation or absent latest session; 1 for absent exact session (`installer_session_not_found`), unavailable query, changed session or invalid evidence. Unknown presence is null, not false. If ambient runtime initialization fails, the stock runner exits 2 with a redacted reason.

### Error Taxonomy
- `CliCoreError::InvalidInput`: Missing required options, invalid integers, unsupported engines/environments, or invalid receipt paths.
- `CliCoreError::CommandFailed`: Missing deployment adapter or other command failures outside the admitted install executor. A composed apply's static preflight rejection is a nonzero `CommandOutcome` with the redacted report. Executor refusals use `installer_execution_refused` with `review_preflight_and_host_preparation`; ambiguous effects use `installer_recovery_required` with `reconcile_target_before_retry`. Neither emits the raw cause or asserts cleanup.
- `CliCoreError::UnknownCommand`: Unrecognized namespace/name dispatches.

---

## 4. Usage Patterns & Invariants

- **Bootstrap Isolation:** Plan, preflight, apply, and native update commands declare explicit targets:
  stock CLI dispatch must not initialize the ambient runtime for them. Apply
  admits and opens only the plan's target through installer ports; status
  continues to read from the selected runtime database.
- **Dry-Run Non-Mutation:** All commands supporting dry-run must return early without touching database connections or executing filesystem mutations.
- **Secret Redaction:** Commands displaying plan outputs must invoke `redact_install_plan` to guarantee plaintext passwords and connection URLs never appear in terminal output.
- **Supply Authority Integrity:** Distributed install invocations strictly verify Ed25519 signatures and composition hash equivalence of admitted static distribution receipts.

---

## 5. Verification & Testing Matrix

- `src/contract_tests.rs`: Comprehensive test suite verifying provider construction, descriptor registration, dry-run execution, option validation, and error paths without requiring a live database.
- `tests`: Regression tests validating CLI execution against simulated runtime compositions.

`install observe-backup-composition --event-delivery outbox|iggy` is an
explicit-target read-only command using only the linked distribution and
canonical migration inventory. It returns exact archive-compatible registry
page JSON and migration-plan JSON strings and SHA-256 values, shared-schema
roster, composition identity and false authority flags. Reject unknown or
additional options and unavailable profiles. Signed target inspection
recomputes the identical registry digest using the same linked roster.
