# rustok-money

The platform kernel leaf implements the single currency-exponent, rounding
and fixed-point conversion contract documented in
[the canonical money owner ADR](../../../DECISIONS/2026-10-07-canonical-money-owner.md).
No module runtime, database, HTTP or host dependency is permitted. Runtime
consumers may use `rustok-core::money`, which reexports the same definitions;
portable contracts use this leaf directly without importing the runtime core.
