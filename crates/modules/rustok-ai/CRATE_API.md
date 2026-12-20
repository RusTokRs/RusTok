# rustok-ai / CRATE_API

## Platform Capability Bindings
- Implements `RusToKModule` via `AiModule`.
- With `migrations` (included by `server`), exposes its internal `migrations`
  module and `AiMigrationSource`. The runtime and global migrator use the
  same owner package, schema source and canonical slug.
- Integrates with `rustok-core`, `rustok-mcp`, `rustok-runtime`, and `sea-orm`.
- Provides Rig-based inference provider bindings (Gemini, Vertex AI, Bedrock, OpenAI-compatible).

## Domain Collaborations
- Collaborates with `rustok-ai-content`, `rustok-ai-order`, `rustok-ai-product`, and `rustok-ai-media` for vertical AI tasks.
- Collaborates with `rustok-ai-admin` as a registered admin module package.
- Distribution wires the optional Blog, Product and Media factories. A
  saved write task requires its direct handler and writer before dispatch.
  Blog edits require an unscheduled draft at the expected revision. Product
  copy uses the selected command authority. Media owns image storage.
## Public surface
- `pub mod module`: Native module definition (`AiModule`).
- `pub mod agent`: Agent descriptor catalog, stage statuses, and principals (`AgentCatalog`, `AgentDescriptor`, `AgentKind`, `AgentPrincipal`).
- `pub mod direct`: Task execution for first-party verticals.
- `pub mod engine`: Rig engine wrappers, provider configurations, and completion runtimes.
- `pub mod error`: Error definitions (`AiError`).
- `pub mod ports`: Neutral port definitions (`AiStructuredTaskPort`).
- `pub mod rag`: Provider-neutral RAG contracts, chunking, and document embeddings.
- `pub use module::AiModule`.

## Minimum Contract Set

### Input DTOs/Commands
- Agent run requests, chat session inputs, and task execution commands.
- Provider profile configurations (`ProviderSlug`, `ProviderTargetId`, `SecretRef`).
- Structured task requests with policy, schema, input digests, and limits.

### Domain Invariants
- AI is deployment-scoped (`ModuleKind::Core`) and globally active across tenants.
- Permission enforcement: effective permissions are the intersection of initiating subject and agent principal.
- Closed agent taxonomy (`product`, `code`, `orchestrator`, `review`).
- All executions expose content-free request bindings to support durable recovery without raw input retention.

### Events / Outbox Side Effects
- AI task executions publish run events, completion receipts, and outbox notifications when configured.

### Errors / Failure Codes
- Provider failures, egress denials, and schema validation errors produce typed `AiError` variants.

## Optional Blog, Product and Media integrations

`ports::integration::AiIntegration` owns the integration declarations and
`inherit` / `enabled` / `disabled` intent. The selected Modules readers supply
active composition, effective tenant policy and settings; a separate uncached
RBAC reader supplies current caller grants, and for Blog the role used for
editorial scope. Availability and grants are point-in-time inputs, not a
substitute for the target owner's checks or commit-time authorization.

## Optional Order status

`order_status_reader::order_status_enabled` resolves the AI setting against
`ORDER_STATUS_DEFAULT` in the active composition. It returns an error on
malformed intent. The existing `SharedAiOrderStatusReaderFactory` is optional.
The Order-owned port requires tenant-wide scope in both the admitted
permission ceiling and current persisted authority. An authorization
failure does not turn into a partial status response.
Only a complete, authorized batch reaches structured provider input.
Run diagnostics contain the source, count, deadline and sanitized errors.
Model output remains sensitive and requires human review.
