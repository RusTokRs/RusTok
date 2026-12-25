# Implementation plan for `rustok-automation`

## Current state

The scaffolded module owns both admin authoring packages, the template
catalog, webhook ingress and the installed scenario step providers.
The Workflow ports package is the only dependency on the process domain.
There are no Automation tables or background workers.

## Delivery contract

1. Publish the [ownership decision](../../../../DECISIONS/2026-12-22-workflow-and-automation.md) and document operator cutover.
2. Generate the optional native module through `cargo xtask module new automation`. Select Workflow as its dependency and keep storage with Workflow.
3. Move templates, authoring UI, incoming webhook handling and integration steps. Reject unsupported actions. Exercise a real template through the runtime.
4. Verify that withdrawing Automation prevents use of its integrations for that tenant while another enabled tenant and native Workflow operations continue.
5. Validate both admin packages, generated registry, module metadata and documentation. Record evidence separately from deployment acceptance.

## Local evidence on 2026-12-23

The native scaffold registered the module with the workspace and Distribution.
The initial command omitted a database and generated UI so the existing
authoring surfaces could be moved into the new owner.

```sh
cargo xtask module new automation --title Automation --description "Tenant-authored scenarios and integrations powered by Workflow" --category productivity --no-db --no-ui
```

This is the creation record. Do not rerun it for an existing installation.
The module contract and step unit tests passed. The [GraphQL integration
test](../tests/scenario_graphql.rs) exercised the installed author and a
real template with two tenants. Both admin packages passed the Next.js test
command, ESLint and TypeScript checks. The [Workflow plan](../../rustok-workflow/docs/implementation-plan.md)
tracks the shared manifest check and outstanding deployment evidence.

## Public contracts

- [x] [Webhook admission](../src/webhook.rs) resolves the installed Tenant
  read factory and Workflow scenario factory from host runtime extensions.
  Tenant lookup has a bounded deadline; a missing provider fails closed
  rather than falling back to a local reader. The original signed bytes
  are passed to the Workflow owner. Source regressions cover missing
  bindings, exact tenant resolution and duplicate signature headers.
  Runtime execution and webhook deployment evidence still require maintainer tests.

### Tenant read factory contract cutover (pass 1)

On base `c7b2ebc34d`, CodeGraph `callers TenantReadFactory` and `impact
TenantReadFactory` traced the owner registration, Automation webhook and
its selected-provider regression. Source cross-check found no other native
consumer of the former Tenant runtime factory. Publish the same factory
in `rustok-tenant-ports` as `TenantReadFactory<C>`: the Tenant owner registers
its concrete connection type, the Automation consumer resolves that exact
type and does not link the Tenant runtime. Normal/build dependency tree
confirms the absence of the Tenant owner package. The existing signed byte
and no-default-tenant invariants are unchanged. The consumer independently
bounds the selected provider call to the same five-second deadline; rejects
wrong or inactive identities before Workflow dispatch; and maps a provider
invariant violation to unavailable, not caller validation failure.
Six focused webhook regressions and one Tenant owner registration test passed
on the cutover working tree before its inclusion in `9b28613e23`. Automation's
strict remediation gate passed after the HTTP header comparison correction;
`verify-automation-owner-boundary.mjs` and Tenant library Clippy on refreshed
`c5bc21e86f` also passed. CodeGraph now resolves the portable definition,
owner registration and three selected-provider regression call sites. The
Tenant all-targets gate is not green: its unrelated PostgreSQL migration test
still has the pre-existing needless-borrow warning. This is not deployment proof.
The Workflow ports runtime dependency, installation and actual webhook
publication/deployment remain separate open operations.

## Build selection

- [x] The [Automation preset](../../../../docs/modules/module-presets-plan.md#native-selector-recheck)
  selects Automation, Workflow, Flex and Media. Both admin packages are
  declared in the module manifest. Workflow remains independently selectable.
- [ ] Compare stock and Marketplace intent with the [Manifest tests](../../../libs/rustok-manifest/docs/implementation-plan.md#profile-verification).
  Verify both clients can select and run a template when admitted. Check
  the [Admin feature plans](../../../../docs/modules/admin-parity.md#build-selection)
  and prove withdrawal leaves native process execution intact.

## Verification

Use a fresh database and a copy with existing definitions. Confirm the same
IDs, versions, permissions and receipt counts before and after cutover. Enable
both modules for one tenant and Workflow alone for another. Verify successful
execution, denied catalog access, missing provider, duplicate event delivery
and no automatic redelivery of an ambiguous external request. Retain the
previous binary until all in-flight work has been accounted for.

## Linear scenario editor

Both admin packages now author the installed scenario step kinds through the
Workflow public mutations. The editors provide starter JSON for each kind,
editable positions, timeouts, error policy, and validation for signal waits,
cron delays and retry bounds. Use a free integer position to reorder a step;
the Workflow owner rejects position collisions under the parent row lock.
A blank timeout preserves the configured/default timeout. The Workflow
operator workspace remains the only execution journal. Both editors expose
the confirmed execution ID and a link to that journal.

Node tests cover trigger and step input preparation. Leptos core and Workflow
owner regression tests require the maintainers' Rust test run.

## Execution admission

The Workflow public step contract separates pure configuration validation
from current provider authorization and effect dispatch. Automation uses the
same parser for static authoring checks and execution for Condition, HTTP and
Transform. Workflow checks the whole plan before the first receipt/effect,
including preclaimed cron runs. HTTP hostname resolution is intentionally
performed at dispatch (and pinned); configuration validation never contacts a
remote destination. Existing durable work still checks current authority
during dispatch. Invalid or ambiguous positions cannot be admitted.

Script and notification adapters remain optional, unbound providers. Their
contracts require authenticated tenant/actor scope and a stable execution
effect key; the generator may be registered by its owning module using
`ScenarioGenerator`, with no server-specific schema injection. Do not mark
these actions available until a real owner implements and registers them.
