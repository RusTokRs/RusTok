# rustok-mcp implementation plan

## Current state

`rustok-mcp` owns the RusToK MCP adapter over `rmcp`: typed tools, access
policy, runtime binding, audit hooks, Alloy scaffold review/apply, MCP
management contracts, GraphQL, REST DTOs, and owner-owned Next/Leptos admin
surfaces and its embedded persistence implementation. `apps/server` supplies authentication/RBAC extraction,
and composition; it must not recreate MCP DTOs or workflows. The current
protocol surface includes stdio plus authenticated RusToK HTTP JSON/SSE routes.
The owner crate also exposes one transport-neutral, read-only registry-tool
invoker. The server uses it for both remote transport and the admitted-artifact
`platform.mcp` route, so tool authorization is not reimplemented by either
host path.

The authenticated remote MCP transport also composes remote-only Alloy import
and script-authoring tools. Every authoring call derives tenant and actor
identity from the persisted runtime binding, requires `scripts.manage`, checks
identity-to-binding tenant equality before audit, and creates the same tenant-scoped owner
service used by HTTP and GraphQL. Responses and audit metadata are
source-redacted; generic stdio MCP does not advertise those operations.

Generic stdio and in-process MCP expose Alloy scaffold assistance only. They do
not expose tenant-owned Alloy script reads, CRUD, validation, or execution,
because the generic adapter cannot construct the owner-scoped Alloy runtime
that binds a tenant and actor. Canonical script authoring is composed only by
the host over Alloy HTTP, GraphQL, and authenticated remote MCP.

Every staged, reviewed, and applied Alloy scaffold response includes an
owner-issued `sha256:` source digest. The digest is computed from the canonical
logical crate root and generated source files, excluding operational guidance;
the AI host retains that typed receipt separately from redacted tool output.

## FFA/FBA status

- FFA status: `in_progress`.
- FBA status: `boundary_ready` (`core_transport_ui`).
- Structural shape: `core_transport_ui`
- `McpManagementPort` is the owner contract. REST, GraphQL and Leptos native share its embedded provider and the owner migration source. The Leptos package uses
  `HostRuntimeContext` for native `#[server]` functions while retaining the
  parallel GraphQL/headless adapter. Next and Leptos hosts mount owner packages
  without owning MCP management logic.
- Evidence: `scripts/verify/verify-mcp-admin-boundary.mjs`,
  `scripts/verify/verify-api-surface-contract.mjs`, and ADR
  [MCP management owner boundary](../../../../DECISIONS/2026-07-10-mcp-management-owner-boundary.md).
- Source-lineage evidence: `cargo test -p rustok-mcp --lib` covers stable
  source-digest computation and its propagation through stage/review/apply.

## Next results

1. **Obtain authenticated browser parity evidence.** Exercise client, policy,
   token rotation/revocation, audit, and staged Alloy draft review/apply in both
   `/dashboard/mcp` and `/mcp`. Done when native and GraphQL paths have the
   same authorization, transaction-claim, recovery, and visible audit result.
   Verify the direct route and sidebar with and without effective `mcp:manage`;
   neither client expects a tenant module named `mcp`.
2. **Expose standard MCP Streamable HTTP.** Define the remote
   session bootstrap, consent, authorization, token storage, HTTPS/TLS,
   redirect validation, SSRF-safe discovery, audit/telemetry, and failure
   policy for the standard endpoint. Done when a remote integration test
   proves these controls without token passthrough.
3. **Stage new MCP capabilities by owner contract.** Add resources, prompts,
   roots, sampling, logging, completions, or subscriptions only after a named
   product consumer, permission/policy model, audit semantics, and rollout
   evidence exist. Done when no capability bypasses the management boundary or
   becomes an AI-provider responsibility.
4. **Preserve the artifact capability boundary through worker isolation.**
   The production host maps only the stable `rustok` alias to the owner-defined
   registry tool surface, derives a service identity from the exact admitted
   artifact, applies `McpAccessContext`, and requires durable redacted audit
   before invocation. An isolated sandbox worker must return capability calls
   to this host adapter; it must never receive an MCP endpoint, token,
   credential, database handle, or network client.
5. **Completed: compose remote Alloy authoring through the owner runtime.**
   Authenticated remote JSON/SSE tool calls resolve a durable MCP binding,
   require `scripts.manage`, verify identity-to-binding tenant equality, and
   create the tenant-scoped Alloy owner service. Commands are typed and
   source-bearing responses and audit metadata are redacted; owner SeaORM
   integration evidence rejects a cross-tenant mutation. The remote-only tool
   names are statically guarded from generic stdio/in-process MCP.

6. **Prepare the independent owner profile.** Publish the transport-neutral contracts
   in the canonical MCP ports package when a remote owner consumer is composed.
   Verify its dependency graph and run the same management cases against the
   embedded and independent provider before enabling the profile.

## Verification

- Contract tests cover every public use case.
- `npm run verify:mcp:admin-boundary`
- `node scripts/verify/verify-api-surface-contract.mjs`
- `node scripts/verify/verify-axum-runtime.mjs`
- `cargo check -p rustok-mcp-admin --features ssr`
- `cargo test -p rustok-mcp --lib`

## Phase FS-07 audit and remediation status

- **Scope:** `rustok-mcp` (control plane, RMCP adapter, Alloy bridge), `rustok-mcp-admin` (Leptos admin UI package), and Next.js admin adapter parity (`apps/next-admin/packages/rustok-mcp`).
- **Cargo metadata:** Workspace standardization applied (`rust-version.workspace = true`, `repository.workspace = true`, `readme = "README.md"`).
- **Universal Logic Dimensions:** Verified bounds, anti-swallowing, state integrity, and redacted audit receipts across stdio and remote SSE transports.
- **Verification evidence:**
  - `cargo test -p rustok-mcp --lib` (25 unit tests passed)
  - `cargo test -p rustok-mcp --test tools` (8 tests passed)
  - `cargo test -p rustok-mcp --test contract_surface` (1 test passed)
  - `cargo test -p rustok-mcp-admin` (4 tests passed)
  - `cargo check -p rustok-mcp-admin --features ssr` (passed)
  - `node scripts/verify/verify-mcp-admin-boundary.mjs` (passed)
  - `node scripts/verify/verify-api-surface-contract.mjs` (passed)
  - `node scripts/verify/verify-axum-runtime.mjs` (passed)

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [MCP reference index](../../../../docs/references/mcp/README.md)
- [MCP management owner ADR](../../../../DECISIONS/2026-07-10-mcp-management-owner-boundary.md)
