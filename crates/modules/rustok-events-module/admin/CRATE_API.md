# Crate API: rustok-events-admin

## Public surface

### UI Components
- `EventsAdmin`: Root Leptos administration component for event delivery profiles and event monitoring.

### Core
- Event presentation models, delivery profile filters, and status resolution helpers.

### Transport
- Dual-transport facade executing event administration queries and profile mutations.

## Platform Capability Bindings
- Fluid Frontend Architecture (FFA) administration package for `rustok-events`.
- Compatible with Leptos hydration and SSR modes via `rustok-ui-i18n` and `rustok-ui-transport`.

## Domain Collaborations
- Collaborates with `rustok-events` capability and `rustok-events-module` runtime hooks.
- Embeds the Iggy Connector settings panel when Iggy is selected.

## Minimum Contract Set

### Input DTOs/Commands
- `EventsAdmin`: Entrypoint workspace component mounting events administration.
- Host-scoped delivery profile updates.

### Domain Invariants
- Iggy requires a configured connector and an initialized PostgreSQL event journal.
- Zero business logic inside UI view templates; state mapping lives in `core`.
- Mutations execute through selected transport without silent error masking.

### Events / Outbox Side Effects
- Saves the desired profile for activation after a controlled restart.
- Shows the admitted route check independently of the desired profile. This is not a consumer lag or per-tenant queue metric.

### Errors / Failure Codes
- Validation failures reported cleanly in UI without panics.
- Transport failures display accessible error alert feedback.

