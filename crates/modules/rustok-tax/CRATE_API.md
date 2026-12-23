# Tax Crate API Specification

## Public Modules
- `error`: Strongly typed tax domain error variants (`TaxError`, `TaxResult`).
- `module`: Lifecycle descriptor `TaxModule` implementing `RusToKModule`.
- `ports`: Compatibility re-export and owner adapters for the portable `rustok-tax-ports::TaxCalculationPort`.
- `services`: Tax calculation services, policy snapshots, and domain rules.

## Platform Capability Bindings
- **RusToKModule Implementation**: `TaxModule` in `src/module.rs`
- **Module Slug**: `tax`
- **Module Name**: `Tax`
- **Module Kind**: `ModuleKind::Optional`
- **Dependencies**: `[]`
- **Permissions**: None (neutral domain calculation and provider seam).
- **Runtime Extensions**: No module-owned registrations; the host publishes the selected `Arc<dyn TaxCalculationPort>` for consumers.
- **Database Migrations**: In-memory calculation domain; exposes empty `MigrationSource` list.

## Domain Collaborations
- **Commerce / Cart**: Invoked by cart, checkout, and order engines to calculate tax lines for items and shipping.
- **Region**: Resolves jurisdiction and country rules via regional baseline policy snapshots.
- **Channel**: Selects tax calculation provider based on tenant/channel overrides before falling back to region providers.

## Minimum Contract Set
- `TaxCalculationPort`: Portable FBA provider port for calculating tax lines on commerce operations (`contracts/tax-fba-registry.json`).
- `TaxService`: High-level coordination service selecting providers by channel/region and delegating calculations.
- `InProcessTaxCalculationPort`: In-process reference calculation adapter supporting baseline rate calculations and customer exemption.

### Input DTOs/Commands
- `TaxCalculationInput`: `currency_code`, `channel_id`, `customer_tax_exempt`, policy snapshot and taxable amounts; tenant/actor/deadline are in `PortContext`.
- `TaxableAmount`: Line item or shipping option identity, optional class/description, and Decimal amount.
- `TaxPolicySnapshot`: Region baseline rate/inclusion, country rules, selected country and provider/channel override identifiers.

### Domain Invariants
- **Non-Negative Amounts**: Taxable amounts must be non-negative; negative amounts fail closed.
- **Decimal Precision**: Float arithmetic is strictly denied (`#![deny(clippy::float_arithmetic)]`); tax amounts round half away from zero at currency precision.
- **Decimal Bounds**: An intermediate tax line or total outside the supported decimal range returns validation through the canonical port.
- **Currency Parity**: Line tax currencies must strictly match the calculation input currency.
- **Tax Exempt Handling**: Tax-exempt customers produce zero-rate empty tax lines deterministically.
- **Provider Resolution Precedence**: Explicit channel provider override takes precedence over region baseline provider.

### Events / Outbox Side Effects
- Neutral calculation domain; does not emit durable outbox events directly.

### Errors / Failure Codes
- `TaxError::Validation`: Invalid owner policy, unknown provider or arithmetic bounds.
- `PortError`: The canonical port enforces the call policy, validates inputs and provider results, and maps owner validation to `tax.validation`. Shared request and result validation is also available in the portable package for independent consumers.
