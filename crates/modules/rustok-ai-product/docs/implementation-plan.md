# rustok-ai-product implementation plan

## Current state

`rustok-ai-product` owns descriptors and generated-payload validation for
`product_copy` and `product_attributes`. `rustok-ai` consumes the registration
API and composes execution. Product attributes receive product context through
the connector-provided `AiProductReader`, backed by the public `ProductCatalogReadPort`; this support crate must not
own catalog persistence or provider routing. Product copy continues to call the
product owner's explicit localized update service, rather than introducing an
AI-owned write path.

The crate also owns the `product_copywriter` and
`product_attribute_enricher` agent declarations plus the sequential,
approval-gated `product_enrichment` workflow. It validates the owner-level
`product_id` admission shape; the product direct handler remains responsible
for complete tenant, locale, and persistence validation.

## FFA/FBA readiness

- FFA status: `not_started` (no standalone support-adapter UI).
- FBA status: `boundary_ready` (`no_ui_boundary`).
- Structural shape: `no_ui_boundary`
- `ProductCatalogReadPort` / `product.catalog_read.v1` provides
  `read_product_projection`. Degraded behavior is `generate_from_prompt_only`,
  `skip_catalog_enrichment`, and `require_operator_review`.
- Evidence: `crates/modules/rustok-ai-product/contracts/ai-product-fba-registry.json`,
  `crates/modules/rustok-ai-product/contracts/evidence/ai-product-consumer-static-matrix.json`,
  `crates/modules/rustok-ai-product/contracts/evidence/ai-product-runtime-fallback-smoke.json`,
  `crates/modules/rustok-product/contracts/evidence/product-catalog-grpc-maintainer-test-attestation.json`,
  `crates/modules/rustok-ai/src/direct_product_attributes.rs`,
  `scripts/verify/verify-product-remote-consumer-behavior.mjs`, and
  `scripts/verify/verify-ai-product-fba.mjs`.

## Completed direct-execution evidence

`direct::tests::direct_product_copy_updates_only_the_requested_locale_through_catalog_owner`
executes `product_copy` through the composed `rustok-ai` handler and host-bound
Product read and command ports. Its SQLite fixture contains English and Russian
translations; after a Russian request, the test proves that the Russian owner
translation changes while the English title and handle remain unchanged. This
keeps generated copy inside the product owner boundary and does not add an
AI-specific product port or persistence path.

The command port is required before generation starts. The gRPC test connects both
ports to an authenticated loopback Product provider and gives AI a separate database
without Product tables. The test checks that the owner stores the generated locale
and preserves the source locale. This covers the handler and its Product ports.

`direct::tests::direct_product_attributes_returns_review_only_suggestions_without_product_write`
proves the complementary attributes boundary. It reads the product through the
connector-provided `AiProductReader`, returns validated suggestions marked
`review_required=true` and `persistence=none`, and verifies that the localized
product record is unchanged. The same direct path has explicit unavailable-port
and deadline tests: it generates from submitted prompt context, records a
typed degraded reason, skips catalog enrichment, and still cannot write product
data. Applying an attribute remains an explicit owner-owned operator action
rather than an implicit AI write.

A source-complete gRPC loopback harness now exercises the same product-context
function through `GrpcProductCatalogReadProvider` and an external
`ProductCatalogReadRuntime`. Remote `Unavailable` and `Timeout` errors preserve
their typed code and retryability while catalog enrichment is skipped. The
production result remains review-required and non-persistent. On 2026-07-29 the
repository maintainer-attested that
`cargo test -p rustok-ai --features server --lib remote_product_` passed. The
implementation agent did not independently execute it and raw logs were not retained.
The registry keeps the base `source_complete_execution_pending`
production status while `maintainer_harness_status` records the bounded harness
result. Promotion requires the combined deployment capture.

On 2026-11-10, the authenticated GraphQL `product_attributes` task passed locally
against a separate Product process and database. The task sent the owner projection
to a deterministic local model. Missing or unavailable Product returned typed
reasons and generated from the submitted prompt. All three results required review
and left Product data unchanged.
[Mounted AI execution details](../../rustok-product/docs/implementation-plan.md#mounted-ai-product-attributes-2026-11-10)

## Next results

1. **Keep generated-output safety covered.** Product-copy has direct
   owner-persistence evidence that preserves a non-target locale; product
   attributes are explicitly review-only and cannot write a product. Extend
   these tests whenever a product-owned apply command is introduced.
2. **Execute the remote Product consumer harness — maintainer-attested complete.**
   The command `cargo test -p rustok-ai --features server --lib remote_product_`
   is retained in the Product gRPC attestation packet as passed without raw logs.
   Do not promote the remote profile from this bounded result alone.
3. **Retain authenticated separate-process Product execution.** Repeat the AI
   request against the deployment used for the combined Product capture and
   retain sanitized logs or CI artifacts before changing the production remote status.
4. **Composed product-agent workflow evidence is covered.**
   `service::product_agent_workflow_persistence_tests::product_enrichment_workflow_persists_owner_bindings_and_approval_gates`
   creates the product-owned principals and capability-compatible model
   assignments, validates both owner inputs, and proves the durable approval,
   lease, dependency-promotion, and completion lifecycle for
   `product_enrichment`. Its `attributes` stage executes through the canonical
   task runner and registered `product_attributes` direct handler with a
   deterministic test provider, while the `copy` handler retains its separate
   owner-persistence runtime evidence. No product-specific executor exists in
   `rustok-ai`.

## Host-composed adapter controls

`rustok-ai-product` has no standalone Leptos or Next.js screen. Product copy
and attribute controls are composed by the capability-owned `rustok-ai` admin
surfaces through the standard native task-job / parallel GraphQL contract. This
keeps product AI as an adapter and prevents a second product-owned AI route.

## Verification

- `npm run verify:ai-product:fba`
- `npm run verify:ai:domain-verticals`
- `node scripts/verify/verify-product-remote-consumer-behavior.mjs`
- `node scripts/verify/verify-product-remote-consumer-behavior.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-maintainer-test-attestation.mjs`
- `node scripts/verify/verify-product-catalog-grpc-maintainer-test-attestation.test.mjs`
- `cargo test -p rustok-ai-product --lib`
- `cargo test -p rustok-ai --features server --lib direct_product_attributes_`
- `cargo test -p rustok-ai --features server --lib remote_product_`

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [AI product FBA registry](../contracts/ai-product-fba-registry.json)
