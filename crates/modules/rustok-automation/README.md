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

[Webhook admission](docs/implementation-plan.md#public-contracts) still
constructs the Tenant reader locally. The Automation preset currently omits this module. Stock selects it, but
standalone Admin feature selection omits its UI. See [build selection](docs/implementation-plan.md#build-selection).

No visual graph scheduler or credential vault is provided. Script generation
requires a registered runner. External integrations need explicit bindings.
