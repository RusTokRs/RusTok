# rustok-profiles-cli / CRATE_API

## Public surface

### Command Providers & CLI Entrypoints
- `ProfilesCommandProvider`: implements `CommandProvider` from `rustok-cli-core` to dispatch profile operational commands.

### Commands
- `profiles backfill`: backfill missing user profile records for tenant users with dry-run support.

## Platform Capability Bindings
- **CLI Runtime Dispatch**: Integrates into the host operator CLI runtime through `CommandProvider`.
- `execute_in_workspace` receives the resolved workspace from the CLI host. Profiles has no workspace lookup or provider selection.

## Domain Collaborations
- **`rustok-profiles`**: Core profile domain module providing `ProfileService`, `ProfileMutationService`, and `ProfilesReader`.
- **`rustok-auth`**: Reads authentication user records via `AuthUserBackfillReadPort`.
- **`rustok-customer-ports`**: Optional host-provided `CustomerReadPort` enriches
  profiles in batches of at most 500. Without the provider, Auth name and
  the workspace locale are used. A present provider's errors fail closed.
  The Profiles CLI does not link the Customer owner implementation.
- **Events**: Resolves the transactional publisher for profile backfill.

## Minimum Contract Set

### Input DTOs/Commands
- `CommandRequest` supplies options and dry-run flags. The separate `CommandWorkspace` supplies the ID, slug and default locale.
- `CommandDescriptor`: metadata describing command names, usage, and capability flags.
- `ProfileBackfillRequest`: backfill parameter specification for profile batch synchronization.

### Domain Invariants
- **Dry-Run Safety**: Backfill commands supporting dry-run must compute operations without committing database mutations.
- Each invocation operates on one host-selected workspace. Only the resolved ID scopes user reads and profile writes.
- **Fail-Closed Verification**: Partial read failures during user lookup must return typed domain errors rather than skipping records silently.

### Events / Outbox Side Effects
- Emits profile creation and update events through `TransactionalEventBus` when dry-run is disabled.

### Errors / Failure Codes
- `CliCoreError`: standardized CLI execution errors (e.g. invalid arguments, execution failure).
- Failure codes: `profiles.backfill_host_unavailable`, `profiles.backfill_user_read_failed`, `profiles.backfill_enrichment_read_failed`.
