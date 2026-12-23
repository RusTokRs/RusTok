#!/usr/bin/env node

// Read-only source assertions, not Rust, SQL, relay or regression execution.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { containsMarker, spaced } from "./lib/source-text.mjs";
import { rustFunctionBody } from "./verify-cart-priced-write-context.mjs";

const repository = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);
export const sourceFiles = {
  events: "crates/modules/rustok-inventory/src/stock_events.rs",
  inventory: "crates/modules/rustok-inventory/src/lib.rs",
  shipment: "crates/modules/rustok-inventory/src/shipment_stock.rs",
  scope: "crates/modules/rustok-inventory/src/shipment_stock/scope.rs",
  returns: "crates/modules/rustok-inventory/src/return_restock.rs",
  outbox: "crates/libs/rustok-outbox-storage/src/transport.rs",
  bus: "crates/libs/rustok-core/src/events/transactional.rs",
  search: "crates/modules/rustok-search/src/ingestion.rs",
  searchModule: "crates/modules/rustok-search/src/module.rs",
  projectionDriver: "crates/modules/rustok-search/src/projection_driver.rs",
  productSearch: "crates/modules/rustok-product/src/search_projection.rs",
  productCatalog: "crates/modules/rustok-product/src/services/catalog/projection.rs",
  productModule: "crates/modules/rustok-product/src/module.rs",
  physical:
    "crates/modules/rustok-commerce/tests/shipment_stock_provenance/stock_events.rs",
  parent: "crates/modules/rustok-commerce/tests/shipment_stock_provenance.rs",
  target:
    "crates/modules/rustok-commerce/tests/order_inventory_reservation_test.rs",
  companion: "scripts/verify/verify-inventory-stock-events.test.mjs",
  evidence:
    "crates/modules/rustok-inventory/contracts/evidence/native-stock-outbox-source.json",
};
export const sourcePaths = Object.values(sourceFiles);

export function verifyInventoryStockEvents({ root = repository } = {}) {
  const failures = [],
    sources = {};
  for (const [key, file] of Object.entries(sourceFiles)) {
    try {
      sources[key] = fs.readFileSync(path.join(root, file), "utf8");
    } catch {
      failures.push(`missing source: ${file}`);
    }
  }
  const require = (source, marker, label) => {
    if (!containsMarker(source, marker))
      failures.push(`${label}: missing ${marker}`);
  };
  const forbid = (source, marker, label) => {
    if (containsMarker(source, marker))
      failures.push(`${label}: forbidden ${marker}`);
  };
  const before = (source, first, second, label) => {
    const text = spaced(source ?? "");
    const a = text.indexOf(spaced(first)),
      b = text.indexOf(spaced(second));
    if (a < 0 || b < 0 || a >= b)
      failures.push(`${label}: ${first} must precede ${second}`);
  };
  const body = (source, name) => {
    const result = rustFunctionBody(source ?? "", name);
    if (!result) failures.push(`missing function body: ${name}`);
    return result ?? "";
  };
  const implementation = sources.events?.split("#[cfg(test)]")[0] ?? "";
  const prepare = body(implementation, "prepare");
  const publish = body(implementation, "publish");
  const changes = body(implementation, "validate_changes");
  const quantities = body(implementation, "load_available_quantities");

  require(sources.inventory, "mod stock_events;", "private native module is registered");
  forbid(
    sources.inventory,
    "pub mod stock_events;",
    "no new public stock-event capability",
  );
  require(implementation, "const MAX_STOCK_EVENT_LEVELS: usize = 1024", "bounded changed-level batch");
  require(changes, "changes.len() > MAX_STOCK_EVENT_LEVELS", "bounded changed-level batch");
  require(changes, "!seen.insert(change.key())", "duplicate level identity refuses");
  require(changes, "change.old_stocked == change.new_stocked && change.old_reserved == change.new_reserved", "physical equality only");
  forbid(
    changes,
    "change.available_delta() == 0",
    "equal availability must still invalidate a physical change",
  );
  for (const marker of [
    "if changes.is_empty()",
    "return Ok(Self::default())",
    "validate_projected_quantities(",
  ])
    require(prepare, marker, "preparation is bounded and can represent the final batch");
  before(
    prepare,
    "if changes.is_empty()",
    "event_actor_id(",
    "no-movement avoids new event dependencies",
  );
  forbid(prepare, "publish_in_tx(", "preparation never publishes");
  for (const marker of [
    "if self.changes.is_empty()",
    "load_available_quantities(",
    "for change in self.changes.into_values()",
    "DomainEvent::InventoryUpdated {",
    "old_quantity:",
    "new_quantity:",
    "self.before",
    "after",
    "events.publish_in_tx(",
    "txn, self.tenant_id, self.actor_id, event",
    '"inventory.stock_event_persistence_unavailable"',
  ])
    require(publish, marker, "canonical same-transaction physical invalidation");
  before(
    publish,
    "load_available_quantities(",
    "publish_in_tx(",
    "actual after-source snapshot precedes publication",
  );
  for (const marker of [
    "OutboxTransport",
    "OutboxEventWriter",
    '"sys_events"',
    "event_bus.publish(",
    "quantity.max(",
    "saturating_",
  ])
    forbid(
      implementation,
      marker,
      "no raw writer, secondary pipeline or quantity clamping",
    );
  for (const marker of [
    "bindings.len() > MAX_STOCK_EVENT_LEVELS",
    "SUM(il.stocked_quantity)",
    "SUM(il.reserved_quantity)",
    "LEFT JOIN stock_locations l ON l.id = il.location_id",
    "l.tenant_id = {} THEN 0 ELSE 1",
    "WHERE il.inventory_item_id IN ({placeholders}) GROUP BY il.inventory_item_id",
    "foreign_locations != 0",
    "quantities.len() != bindings.len()",
    "representable_quantity(available)",
  ])
    require(quantities, marker, "bounded tenant-proved global quantity snapshots");
  const actor = body(implementation, "event_actor_id");
  require(actor, "Uuid::parse_str(&context.actor.id)", "current human actor identity");
  require(actor, ".filter(|id| !id.is_nil())", "current human actor identity");
  require(actor, "PortActorKind::Service | PortActorKind::System => Ok(None)", "no fabricated service human");
  require(body(
    implementation,
    "representable_quantity",
  ), ".filter(|quantity| *quantity >= 0)", "v1 quantities never become negative");

  const apply = body(sources.shipment, "apply");
  before(
    body(sources.scope, "lock_items"),
    "load_tenant_variants(",
    "products.insert(*variant_id, variant.product_id)",
    "retain already tenant-proved Product identity",
  );
  require(apply, "products.get(variant_id)", "use saved Product identity without fresh eligibility");
  before(
    apply,
    "StockEventPlan::prepare(",
    "let Application::Move(events) = application else",
    "preflight event representability before carrier",
  );
  const probe = spaced(apply).slice(
    spaced(apply).indexOf("let Application::Move(events) = application else"),
    spaced(apply).indexOf("for line in ordered_lines.into_values()"),
  );
  forbid(probe, ".publish(", "rolled-back probe never publishes");
  before(
    apply,
    "active.reserved_quantity = Set(reserved)",
    "stock_events.publish(txn, events, context, OPERATION, product).await?",
    "stock publication participates in F transaction",
  );
  const afterPublish =
    spaced(apply).split(
      "stock_events.publish(txn, events, context, OPERATION, product).await?",
    )[1] ?? "";
  require(afterPublish, "require_remaining_budget(context, started)", "final native budget gate includes publication");
  const returns = body(sources.returns, "restock_returned_items");
  before(
    returns,
    "already_restocked.push(",
    "StockEventPlan::prepare(",
    "exact return replay has no event snapshot dependency",
  );
  before(
    returns,
    "1 => {",
    "let changes = additions",
    "only actually admitted new receipts create changes",
  );
  before(
    returns,
    "StockEventPlan::prepare(",
    "for (key, addition) in additions",
    "return final values checked before physical update",
  );
  before(
    returns,
    "stock_events.publish(&txn, events, &context, RESTOCK_OPERATION, product).await?",
    "txn.commit()",
    "return event commits with receipt and stock",
  );
  require(returns, "products.insert(*variant_id, variant.product_id)", "retain return tenant proof without repricing");

  for (const name of [
    "write_envelope_in_tx",
    "write_contract_envelope_in_tx",
  ]) {
    const write = body(sources.outbox, name);
    require(write, "insert_exact_event(txn, active).await", "unconditional publication requires exact insertion");
  }
  require(body(
    sources.outbox,
    "require_inserted_event",
  ), "if affected != 1", "zero-row insert cannot ACK owner mutation");
  const once = body(sources.outbox, "write_contract_envelope_once_in_tx");
  require(once, "OnConflict::column(entity::Column::Id)", "write-once exact replay remains distinct");
  require(once, "publication_replay_query(txn.get_database_backend(), envelope_id)", "write-once exact replay remains distinct");
  require(sources.bus, "pub async fn publish_in_tx", "existing canonical root API");
  // The event only invalidates a tenant/Product identity. Search must not
  // reconstruct owner stock by applying the descriptive event quantities.
  require(
    body(sources.search, "handles"),
    /DomainEvent::InventoryUpdated\s*\{\s*\.\.\s*\}(?:\s*\|\s*DomainEvent::\w+\s*\{[^{}]*\})*\s*=>\s*self\.product_projection_driver\(\)\.is_some\(\)/,
    "Inventory events require a selected Product Search source",
  );
  require(
    body(sources.search, "handle"),
    /DomainEvent::InventoryUpdated\s*\{\s*product_id\s*,\s*\.\.\s*\}(?:\s*\|\s*DomainEvent::\w+\s*\{[^{}]*\})*\s*=>\s*\{\s*self\.refresh_product_projection\(envelope\.tenant_id,\s*\*product_id\)\s*\.await/,
    "Search invalidates by tenant and Product, not by quantity delta",
  );
  require(sources.searchModule, /registry\.register\(\s*SearchIngestionHandler::with_all_projection_sources\(/, "Search listener is mounted");
  require(sources.searchModule, ".with_additional_projection_sources(&ctx.db, additional_sources)", "Search listener receives the selected owner sources");
  require(sources.productModule, /register_search_projection_source\(\s*extensions,\s*crate::search_projection::ProductSearchProjectionSourceFactory\s*,?\s*\)/, "Product registers its Search source");
  require(sources.productSearch, 'const COMMERCE_SEARCH_SOURCE_MODULE: &str = "commerce";', "Product publishes the Commerce projection scope");
  require(body(sources.productSearch, "reindex_entity_type"), 'Some("product")', "Product owner supports exact entity refresh");
  require(body(sources.search, "product_projection_driver"), 'self.additional_drivers.get("commerce")', "Search selects the Product-owned driver");
  require(
    body(sources.search, "refresh_product_projection"),
    /refresh_owner_entity\(\s*self\.product_projection_driver\(\),\s*tenant_id,\s*"product",\s*product_id\s*,?\s*\)/,
    "Search forwards the same entity and tenant to the Product driver",
  );
  require(body(sources.search, "refresh_owner_entity"), "driver.refresh_entity(tenant_id, entity_type, entity_id)", "Search dispatches owner refresh");
  require(body(sources.projectionDriver, "refresh_entity"), "self.refresh_entity_from_owner(tenant_id, entity_type, entity_id, None, false)", "Search enters owner refresh");
  require(
    body(sources.projectionDriver, "refresh_entity_from_owner"),
    /\(None,\s*None\)\s*=>\s*self\.source\.load_public_entity_in_transaction\(\s*&tx,\s*tenant_id,\s*entity_type,\s*entity_id\s*,?\s*\)\.await\?/,
    "Search reloads the Product projection in its refresh transaction",
  );
  require(
    body(sources.productSearch, "load_public_entity_in_transaction"),
    /catalog\.project_search_document_facts_in\(\s*transaction,\s*tenant_id,\s*entity_id,\s*&locale,/,
    "Product reloads scoped document facts",
  );
  require(
    body(sources.productSearch, "load_public_entity_in_transaction"),
    /build_search_projection_document\(\s*tenant_id,\s*entity_id,\s*&locale,\s*None,\s*&facts\s*,?\s*\)/,
    "Product supplies the reloaded facts to the Search document",
  );
  require(body(sources.productCatalog, "project_search_document_facts_in"), /self\s*\.project_search_document_facts_batch_in\(\s*txn,\s*tenant_id,\s*&\[product_id\],/, "Product uses the bounded owner facts reader");
  const productFacts = body(sources.productCatalog, "project_search_document_facts_batch_in");
  require(productFacts, ".load_search_inventory_batch_in(txn, tenant_id, channel.as_deref(), &variant_ids)", "Product reloads current Inventory for the admitted variants");
  require(productFacts, "quantities: product_quantities", "Product uses the loaded quantities in document facts");
  require(
    body(sources.productCatalog, "load_search_inventory_batch_in"),
    /inventory\s*\.load_available_inventory_by_variant_for_public_channel\(\s*crate::ports::InventoryConnection::Transaction\(txn\),\s*tenant_id,\s*channel,\s*batch\s*,?\s*\)\s*\.await\?/,
    "Product reads Inventory through its transactional owner contract",
  );
  require(
    body(sources.productCatalog, "assemble_search_document_facts"),
    "assemble_search_variant_commerce(&axes.variants, related.prices, related.quantities)",
    "Product passes loaded quantities to its SKU facts",
  );
  require(
    body(sources.productCatalog, "assemble_search_variant_commerce"),
    "let has_channel_stock = quantity.is_some_and(|quantity| quantity > 0)",
    "Only positive owner quantity proves stock",
  );
  require(
    body(sources.productSearch, "build_search_projection_document"),
    "let in_stock = facts.variant_commerce.iter().any(|variant| variant.has_channel_stock)",
    "Search document stock comes from Product facts, not backorder eligibility",
  );
  require(sources.parent, '#[path = "shipment_stock_provenance/stock_events.rs"]', "physical regression module is registered");
  require(sources.parent, "mod stock_events;", "physical regression module is registered");
  require(sources.target, "mod shipment_stock_provenance;", "physical parent is in a test target");

  try {
    const record = JSON.parse(sources.evidence);
    if (
      record.runtime_executed !== false ||
      record.step8_complete !== false ||
      record.source_regressions.executed !== false
    )
      failures.push(
        "evidence must not promote unrun regression/runtime or step8 completion",
      );
    const rustNames = record.source_regressions.rust_cases;
    let rustCount = 0;
    for (const group of rustNames) {
      const key = Object.keys(sourceFiles).find(
        (key) => sourceFiles[key] === group.file,
      );
      for (const name of group.names) {
        require(sources[
          key
        ], `fn ${name}(`, "registered focused Rust regression source");
        rustCount++;
      }
    }
    if (
      rustCount !== record.source_regressions.rust_definition_count ||
      rustCount !== 16
    )
      failures.push(
        "focused Rust regression source count must remain exactly 16 unrun definitions",
      );
    const nodeCount = (sources.companion?.match(/^test\(/gm) ?? []).length;
    if (
      nodeCount !== record.source_regressions.node_definition_count ||
      nodeCount !== 10
    )
      failures.push(
        "Node mutation source count must remain exactly 10 unrun definitions",
      );
  } catch (error) {
    failures.push(`invalid source-only evidence: ${error.message}`);
  }
  return {
    status: failures.length ? "failed" : "passed_source_only",
    failures,
    runtime_executed: false,
    step8_complete: false,
  };
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const result = verifyInventoryStockEvents();
  if (result.failures.length) {
    result.failures.forEach((failure) => console.error(`✖ ${failure}`));
    process.exitCode = 1;
  } else
    console.log(
      "✔ Native Inventory/outbox source contract; Rust, SQL, concurrency, relay delivery, regressions and step 8 remain unverified",
    );
}
