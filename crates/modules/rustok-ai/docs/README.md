# Capability `rustok-ai`

`rustok-ai` is the RusToK capability crate for the AI host/orchestrator layer on top of `rustok-mcp`.

AI is Optional in preset selection. A selected deployment currently keeps its
provider policies, secret handles and durable workers under Core lifecycle protection.
Deployment admission governs that runtime. The effective tenant policy and
the individual integration settings govern access to editor operations.
[Module preset decision and lifecycle cutover](../../../../DECISIONS/2026-12-08-module-presets.md)

The existing owner schema history lives in `rustok-ai/src/migrations`.
The `migrations` feature of this same package exposes the source without
selecting the AI server, inference engines, workers, UI or Alloy through
that feature. Historical schema remains in the global migration plan.

## Purpose

- hold a provider-agnostic Rig engine contract for AI orchestration;
- provide a registry-driven Rig 0.46 runtime. A `base_url`, when required, is a typed
  deployment-target setting subject to server-owned egress policy; credentials are external
  `SecretRef` values, never plaintext;
- call MCP tools through a separate `McpClientAdapter`, rather than mixing provider logic with MCP server;
- store the chat/runtime model: sessions, messages, runs, tool traces, approval requests;
- provide a capability-owned canonical service layer for the persisted control plane.
- own generic AI agent principals and owner-contributed workflow contracts without
  taking ownership of domain operations or role-specific policy.
- own the generic `AiStructuredTaskPort` contract used by domain adapters for
  bounded, billable structured inference without exposing provider engines.
- enforce a tenant-scoped, non-empty egress-classification allowlist on every
  structured provider policy. It is checked for health, routing, estimates,
  reservations, and immediately before a provider call; no permitted provider
  means no execution registration or external egress.

## What is already implemented

### Provider/Runtime Layer

- `ProviderSlug` / `ProviderFeature` registry with typed setting and credential schemas;
- `InferenceEngine` backed by Rig 0.46;
- `RigAgentDriver` with persisted canonical history, host-side trust boundary,
  tool policy, and approval boundaries. Only owner task policy is emitted as a
  system message; user, RAG, and MCP-result context is size-bounded and
  explicitly marked as untrusted before it reaches a provider. Every agent
  run persists a content-free SHA-256 revision of that rendered trusted prompt
  before provider egress and aggregates provider-reported token usage in its
  decision trace; absent or inconsistent provider usage remains explicit
  evidence rather than being relabeled as zero;
- `ToolExecutionPolicy` with sensitive tool calls and approval boundary. Every
  model-originated call is checked against the current allowed inventory and
  typed JSON Schema before it can reach MCP; the agent has fixed turn, tool-call,
  response-token, inventory, argument, and tool-output limits. Owner-declared
  operation classes make workspace mutation, publication, destructive-data,
  trust-policy, static-promotion, and unknown external operations approval-gated
  even if an operator profile does not list them as sensitive;
- `AiRouter` and direct-dispatch layer for first-party verticals without mandatory MCP hop.
- `AgentPrincipal` and `AgentCatalog` enforce the initiating-subject/agent
  permission intersection; owner modules contribute their agent descriptors.
- GraphQL publishes `aiAgentCatalog` and `aiAgentWorkflows` from the
  owner-contributed catalog; hosts do not hardcode code-agent roles or stages.

### MCP integration

- `McpClientAdapter` as a separate layer on top of the RusToK MCP tool surface;
- current MVP wiring uses `rustok-mcp` and does not extend `rustok-mcp` with provider-specific responsibilities;
- Alloy/MCP tool traces and approval-gated execution are already part of the persisted chat flow.
  Trace input/output evidence is redacted to size and SHA-256 facts rather than
  retaining raw MCP payloads. On a new approved execution, the service reloads
  the actor/tenant-scoped MCP inventory and validates the persisted input against
  the current schema before it claims the approval lease; an already durable
  execution outcome is replayed without a second external invocation. Alloy
  scaffold stage/review/apply results additionally retain a typed owner-issued
  source-lineage receipt (`owner`, tool, draft UUID, and source digest); the
  receipt is validated at the adapter boundary and is never inferred from model
  or raw MCP text.

### Persisted Control Plane and Host Composition

- tables:
  - `ai_provider_profiles`
  - `ai_tool_profiles`
  - `ai_chat_sessions`
  - `ai_chat_messages`
  - `ai_chat_runs`
  - `ai_tool_traces`
  - `ai_approval_requests`
  - `ai_structured_executions`
  - `ai_structured_attempts`
  - `ai_structured_budgets`
  - `ai_structured_provider_policies`
  - `ai_structured_reservations`
  - `ai_structured_cancellation_intents`
  - `ai_structured_results`
- owner-owned GraphQL query/mutation/subscription surface in `crates/modules/rustok-ai/src/graphql` for providers,
  tool profiles, sessions, traces and approvals;
- server-side orchestration service `AiManagementService`;
- `AiHostRuntime` is a host-neutral runtime contract; `rustok-ai` accepts
  explicit runtime values and has no host-framework dependency;
- generic manifest/runtime extensions transfer deployment-owned handles into the neutral host
  context and register durable workers. `apps/server` does not construct AI runtime, secrets,
  provider policies, or GraphQL roots.
- Runtime observability now operates in two layers:
  - persisted `decision_trace` and run/session metadata in the control plane;
  - in-process `AiManagementService::metrics_snapshot()` and Prometheus module/span telemetry for router resolution and run outcomes.
- diagnostics snapshot now includes breakdown not only by provider/execution target, but also by
  task profile / resolved locale, so the operator can see routing and multilingual slices without going into raw traces.
- bounded streaming layer includes `AiRunStreamHub` in `rustok-ai`, GraphQL subscription
  `aiSessionEvents(sessionId)` in `rustok-ai` and live incremental output for operator chat /
  provider-backed text runs in both admin hosts for `OpenAI-compatible`, `Anthropic` and `Gemini`.
- direct verticals use the same streaming contract, so direct Alloy / content jobs do
  not lose the live delta/update surface compared to the runtime/MCP path.
- `contracts/stream-cassettes.json` covers normalized owner events for the
  OpenAI-compatible, Anthropic, Gemini, cloud-auth, and deployment-local families.
  These fixtures do not exercise network protocol parsing. Separate SDK transport
  tests exercise OpenAI Chat Completions, Anthropic, and Gemini decoding, fragmented
  tool arguments, and premature EOF without external requests. Rig owns parsing.
- in addition to live subscription, the server layer now holds a bounded recent-event cache; it is accessible
  via `AiManagementService::recent_stream_events(...)` and GraphQL query
  `aiRecentRunStreamEvents(sessionId?, limit?)` for diagnostics and session detail.
- diagnostics surface now also uses bounded recent run history from persisted control
  plane via `AiManagementService::list_recent_runs(...)` and GraphQL query
  `aiRecentRuns(limit?)` to show status/latency/provider/locale history without parsing raw traces.

### UI Packages

- major Leptos operator/admin UI package: `crates/modules/rustok-ai/admin`;
- major Next.js operator/admin UI package: `apps/next-admin/packages/rustok-ai`;
- both UIs already support provider registry with editable `capabilities` and `usage_policy`;
- both UIs show execution metadata (`execution_mode`, `execution_path`) for session/run inspection;
- both UIs support direct job surfaces for `alloy_code`, `image_asset`, `product_copy` and `blog_draft`;
- `locale` field in admin UI is an optional override: empty value leaves the AI runtime
  to use the request locale chain (`request -> tenant default -> en`), rather than forcing `en`;
- both UIs now have focused diagnostics sub-surface for router/run observability:
  - Leptos host: `/ai/diagnostics`
  - Next host: `/dashboard/ai/diagnostics`
- both UIs now support live session stream card via `graphql-transport-ws` subscription
  `aiSessionEvents`, without replacing persisted session detail and trace view.
- both UIs now also show bounded recent stream history, even if the user opened
  diagnostics/session detail after the live stream has already ended.
- both UIs now show recent run history as a separate diagnostics slice on top of persisted
  `ai_chat_runs`, not just aggregate metrics snapshot.
- both hosts act only as composition root:
  - `apps/admin` mounts the Leptos package;
  - `apps/next-admin` mounts the npm package `@rustok/ai-admin`.
- browser-target verification for the Leptos package now includes a separate `hydrate` check, so that
  the WebSocket streaming path is tested not only on SSR.

## Verification

### Opt-in Verus turn-limit pilot

The [module-local pilot](../scripts/verify-agent-turn-limit.py) verifies the
existing `agent_safety::effective_agent_turns` function used by
`RigAgentDriver` to set the runtime turn budget. It extracts the exact Rust
function and constant from the owner source into temporary verifier input;
no alternate runtime implementation, production dependency or CI gate is
introduced. Only the constant's visibility changes in the proof input.

Run with Python 3, Rust 1.100.1 and the pinned
[Verus release 0.2026.12.06.d8ac11a](https://github.com/verus-lang/verus/releases/tag/release%2F0.2026.12.06.d8ac11a)
installed on PATH:

```bash
python3 crates/modules/rustok-ai/scripts/verify-agent-turn-limit.py
# Or provide an explicit path to the installed verifier:
python3 crates/modules/rustok-ai/scripts/verify-agent-turn-limit.py --verus /path/to/verus
```

The specification checks the inclusive bounds, exact in-range result, zero
handling and saturation at the owner limit for every `usize` input. The
ordinary Rust compiler evaluates boundary cases against the current cap of
four. Two isolated negative controls remove the upper cap or always return
one; each must fail an actual postcondition under `--no-cheating`. The
extractor intentionally rejects changed declaration shapes rather than
silently verifying stale code. Neither control modifies the checkout.

Evidence on Linux x86-64 with the pinned versions: two items verified, zero
errors; one Rust boundary test passed (seven input cases); both negative
controls failed their postconditions. A preliminary probe of the actual
`AgentCatalog::effective_permissions` intersection expression was rejected
because Verus does not support the `BTreeSet::intersection` and
`Iterator::cloned` adapter types/functions in this release. No unproved
specification was added to bypass that limitation.

This is evidence for the extracted pure function only, not verification of
`RigAgentDriver`, RBAC, the AI crate, or the complete runtime. In particular,
the verifier relies on its standard-library model for integer `clamp`. Do
not promote this optional pilot to a platform gate or change authorization
logic solely to accommodate the verifier without a separate decision.

### Opt-in live provider connectivity

Live provider probes are intentionally excluded from default test gates. An
operator may run the ignored test only with deployment-owned configuration:

```powershell
$env:RUSTOK_AI_LIVE_PROVIDER_CONFIGS_JSON = '[{...}]'
cargo test -p rustok-ai --features server -- --ignored probes_each_declared_live_provider_target
```

The JSON value is a non-empty array of `AiProviderConfig` values. A credential
reference must use resolver `env` and a key starting with `RUSTOK_AI_LIVE_`;
the test registers only that prefix. Endpoints, cloud identity, model settings,
and the list of targets remain operator/deployment configuration, never tenant
input. The test makes real provider requests and must not be enabled in shared
or default CI.

Connectivity alone does not exercise the durable structured-task contract. A
second ignored probe accepts one `AiProviderConfig` object, makes one billable
structured call through the production runtime path, validates the output
schema, records usage/cost, and then reconstructs the runtime over the same
database to verify encrypted replay without another accounting settlement:

```powershell
$env:RUSTOK_AI_LIVE_STRUCTURED_PROVIDER_CONFIG_JSON = '{...}'
cargo test -p rustok-ai --features server -- --ignored executes_declared_live_provider_through_durable_structured_runtime
```

Every credential reference in this object must use resolver `env` and a key
starting with `RUSTOK_AI_LIVE_`. The probe is operator-only, intentionally
ignored by default, and must be run only against a provider/model where a
billable structured request is approved. The presence of the harness is not
live evidence; retain the deployment run output separately before clearing the
activation gate.

Deterministic database evidence reads the persisted execution, attempt, and
result rows after a structured translation request. It proves that source and
provider-response markers do not occur in the open ledger evidence and that
the retained terminal result is AES-GCM ciphertext rather than plaintext.

## Responsibility Zone

## Scope

### What stays in `rustok-ai`

- orchestration runtime;
- provider abstraction;
- direct first-party execution registry;
- chat/session/approval contracts;
- server-side management service;
- GraphQL query/mutation/subscription roots, DTO and permission checks;
- capability-owned large operator/admin UI packages.

## Integration

### What stays in `rustok-mcp`

- MCP server transport/protocol boundary;
- tool surface and identity/policy/runtime binding;
- absence of provider-specific orchestration and model-host responsibilities.

### Host boundary

- `apps/server` must remain capability-neutral: it may consume generic module runtime and
  transport contributions, but it must not import AI-specific runtime, GraphQL, secret, or
  provider-policy types;
- the platform owner supplies the generic contribution mechanism; `rustok-ai` supplies the
  AI contribution through that mechanism once it exists.

## What is not yet implemented

- production activation of the private canonical `AiStructuredTaskPort`
  implementation through neutral Translation runtime composition and live
  failure/restart evidence. Tenant budget/provider accounting policy
  provisioning is available through permission-checked native and GraphQL
  contracts; the deployment-owned result keyring is published separately, and
  the existing AI scheduler adapter performs recovery/result-cleanup before
  claims. Exact descriptor validation, ordered provider
  inference/fallback, typed failure mapping, deadline/cancellation observation,
  the content-free execution schema and per-execution request binding (owner,
  task, policy/schema/input/evidence digests, classification, and limits),
  request-hash replay/conflict detection, execution leases, durable
  cancellation by execution id or stable owner/idempotency identity (including
  cancellation before registration), tenant budget reservation, atomic terminal
  execution/budget settlement, accounting-aware expired-lease recovery, immutable
  provider pricing and egress-classification policy, provider concurrency acquisition/release,
  per-attempt price snapshot and actual token/cost evidence, exact
  task-descriptor catalog, and authenticated encrypted TTL-bound result replay
  without duplicate billing already exist;
- time-windowed diagnostics/trends on top of the current snapshot/history surface;
- persisted provider fallback/error analytics beyond the current in-process snapshot;
- additional provider families beyond those already implemented (`Anthropic`, `Gemini`, richer native adapters);
- remote MCP bootstrap beyond the current Rustok server wiring;
- separate marketplace/publish flow for AI artifacts.

## Related Documentation

- [README crate](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [README crate `rustok-mcp`](../../rustok-mcp/README.md)
- [Platform documentation map](../../../../docs/index.md)

## Order advisory tasks

In Modules, open AI settings and choose `inherit`, `enabled` or `disabled`
for `order_status`. Save against the current revision. A choice survives
Order being turned off and back on. It cannot grant Order permissions.
With no authorized reader the task can still summarize supplied input.
The [worked example](../../../../docs/modules/module-presets-plan.md#ai-order-worked-example)
includes the profile default, failure cases and regression commands.

## Integration settings for Blog, Product and Media

Open AI settings in Modules. The package declares `blog_drafts`,
`product_catalog` and `media_images`. Each setting can inherit the active
profile default, enable the operation or explicitly refuse it. An owner
toggle leaves the saved choice intact. Blog, Product copy and Media image
jobs require their direct writer before inference. Product attributes can
generate review-only suggestions without live catalogue facts.

The existing direct-job screens are in AI admin. The owner-editor target puts
generation inside the Blog, Product and Media workflows and uses the same
task and policy contracts. If AI or the integration becomes unavailable,
those controls disappear. Saved product copy, drafts and Media assets stay
with their owners. [Owner editor delivery and acceptance](../../../../docs/modules/module-presets-plan.md#810-optional-integrations-in-owner-editors)
