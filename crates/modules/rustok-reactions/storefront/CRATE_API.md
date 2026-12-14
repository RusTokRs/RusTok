# rustok-reactions-storefront / CRATE_API

## Platform Capability Bindings
- Implements Leptos FFA storefront UI components for the shared Reactions capability (`ReactionBar`).
- Integrates with `rustok-ui-core`, `rustok-ui-i18n`, and `rustok-graphql`.

## Domain Collaborations
- Collaborates with `rustok-reactions` GraphQL API for snapshots and reaction mutations.
- Collaborates with content producers (`rustok-blog`, `rustok-forum`) via `ReactionSubjectUiRef`.

## Public surface
- `pub mod core`: Framework-independent validation, control projection and mutation/read settlement.
- `pub mod i18n`: Project Fluent localization helpers.
- `pub mod model`: Public view models (`ReactionAction`, `ReactionSnapshotView`, `ReactionSubjectUiRef`).
- `pub mod transport`: GraphQL reaction transport adapter.
- `pub mod ui`: Leptos presentation components (`ReactionBar`).
- `pub use model::{ReactionAction, ReactionSnapshotView, ReactionSubjectUiRef}`
- `pub use ui::ReactionBar`

## Minimum Contract Set

### Input DTOs/Commands
- `ReactionSubjectUiRef`: Subject reference carrying source, kind, subject UUID, and positive owner revision.
- `ReactionAction`: Reaction mutation action (Add, Remove).
- `ReactionSnapshotView`: Snapshot view model carrying reactions, counts, and active actor states.

### Domain Invariants
- Producer neutrality: does not depend directly on producer storage or internal entity state.
- Tenant and actor identity derived from trusted UI auth context, never accepted as variables.
- Write mutations generate fresh UUID command identity for owner idempotency.
- Counts and revisions remain canonical decimal strings, including full-width u64 values.
- Authentication comes from the canonical host binding. Credential or principal changes and canonical generation changes invalidate old request scopes and actor snapshots; direct owner checks fence reads and writes. Unverified/restricted browser bindings refuse instead of downgrading to guest; verified guest reads exclude actor state and cannot mutate. Stale settlements return no current result.
- Every write outcome is followed by a canonical read; controls remain locked until the read settles, and failed reads remove stale interactive state.

### Events / Outbox Side Effects
- Storefront UI adapter; reactions mutations delegate event dispatch to `rustok-reactions`.

### Errors / Failure Codes
- Network and GraphQL execution errors are safely captured and do not crash UI rendering.
