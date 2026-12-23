# rustok-automation

## Purpose

An optional admin module for tenant-authored linear scenarios running on
[Workflow](../rustok-workflow/README.md).

## Responsibilities

The module supplies the template catalog, draft creation, signed webhook
ingress, condition checks, JSON transforms and outbound HTTP. The
[operator guide](docs/README.md) covers configuration and withdrawal.

## Interactions

Automation requires Workflow for executable plans, clocks and receipts.
See the [API](CRATE_API.md) and [implementation plan](docs/implementation-plan.md).

## Known Limitations

Webhook admission resolves the registered Tenant read factory with a bounded
deadline. Both Leptos and Next.js admin packages exist; build selection and
authoring parity are tracked in [build selection](docs/implementation-plan.md#build-selection). The Automation preset currently omits the authoring module.

No visual graph scheduler or credential vault is provided. Script generation
requires a registered runner. External integrations need explicit bindings.
