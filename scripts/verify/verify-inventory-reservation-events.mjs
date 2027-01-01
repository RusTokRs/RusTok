#!/usr/bin/env node

// Read-only source contract. Never imports regression companions, executes Rust/SQL, or
// generates schema digests. Transport doubles/markers are not delivery/readiness evidence.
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
  family: "crates/libs/rustok-events/src/inventory_reservation.rs",
  wrapper: "crates/libs/rustok-events/src/contract.rs",
  registry: "crates/libs/rustok-events/src/lib.rs",
  root: "crates/libs/rustok-events/src/types/domain_event.rs",
  publication: "crates/modules/rustok-inventory/src/reservation_events.rs",
  service: "crates/modules/rustok-inventory/src/services/inventory.rs",
  productPort: "crates/modules/rustok-inventory/src/product_port.rs",
  selectedReference: "crates/modules/rustok-inventory/src/product_availability.rs",
  productReferenceAdapter: "crates/modules/rustok-product/src/variant_inventory_reference_read_port.rs",
  productReferences: "crates/modules/rustok-product/src/services/catalog_references.rs",
  ports: "crates/modules/rustok-inventory/src/ports.rs",
  actor: "crates/modules/rustok-inventory/src/stock_events.rs",
  adoption: "crates/modules/rustok-inventory/src/reservation_adoption.rs",
  native:
    "crates/modules/rustok-inventory/admin/src/transport/native_server_adapter.rs",
  transactional: "crates/libs/rustok-core/src/events/transactional.rs",
  core: "crates/libs/rustok-core/src/events/contract_delivery.rs",
  bus: "crates/libs/rustok-core/src/events/bus.rs",
  handler: "crates/libs/rustok-core/src/events/handler.rs",
  memory: "crates/libs/rustok-core/src/events/memory.rs",
  factory: "apps/server/src/services/event_transport_factory.rs",
  hostIggy: "crates/modules/rustok-events-module/src/runtime_preparation.rs",
  eventRuntime: "crates/modules/rustok-events-module/src/event_runtime.rs",
  historicalRoute: "crates/modules/rustok-outbox/src/historical_route.rs",
  iggyWorker: "crates/modules/rustok-events-module/src/iggy_module_delivery_worker.rs",
  broker: "crates/modules/rustok-outbox/src/iggy_publisher.rs",
  iggyConsumer: "crates/modules/rustok-outbox/src/iggy_module_delivery.rs",
  dispatcher: "apps/server/src/services/module_event_dispatcher.rs",
  generation: "apps/server/src/services/tenant_cache_generation.rs",
  gate: "apps/server/src/services/tenant_generation_delivery_gate.rs",
  artifacts: "crates/modules/rustok-modules/src/event_delivery.rs",
  ingestion: "crates/modules/rustok-search/src/ingestion.rs",
  projector: "crates/modules/rustok-search/src/projector_core.rs",
  persistence:
    "crates/modules/rustok-commerce/tests/inventory_reservation_events.rs",
  target: "crates/modules/rustok-commerce/tests/inventory_service_test.rs",
  evidence:
    "crates/modules/rustok-inventory/contracts/evidence/reservation-events-source.json",
  companion: "scripts/verify/verify-inventory-reservation-events.test.mjs",
};
export const sourcePaths = Object.values(sourceFiles);

export function verifyInventoryReservationEvents({ root = repository } = {}) {
  const failures = [];
  const sources = Object.fromEntries(
    Object.entries(sourceFiles).map(([name, file]) => [
      name,
      fs.readFileSync(path.join(root, file), "utf8"),
    ]),
  );
  const runtime = (source) =>
    source.split(
      /#\[cfg\(test\)\]\s*(?:#\[path\s*=\s*"[^"\n]+"\]\s*)?mod\s+\w+\s*[;{]/,
    )[0];
  const require = (source, marker, label) => {
    if (!containsMarker(source, marker))
      failures.push(`${label}: missing ${marker}`);
  };
  const forbid = (source, marker, label) => {
    if (containsMarker(source, marker))
      failures.push(`${label}: forbidden ${marker}`);
  };
  const body = (source, name) => {
    const value = rustFunctionBody(source, name);
    if (!value) failures.push(`missing function ${name}`);
    return value ?? "";
  };
  const before = (source, first, second, label) => {
    const text = spaced(source),
      a = text.indexOf(spaced(first)),
      b = text.indexOf(spaced(second));
    if (a < 0 || b < 0 || a >= b)
      failures.push(`${label}: ${first} must precede ${second}`);
  };
  const family = runtime(sources.family),
    publication = runtime(sources.publication);
  for (const marker of [
    "inventory.reservation.changed",
    "INVENTORY_RESERVATION_EVENT_SCHEMA_VERSION: u16 = 1",
    "impl sealed::Sealed",
    "impl EventContract",
    "impl ValidateEvent",
    'validate_not_nil_uuid("product_id"',
    'validate_not_nil_uuid("variant_id"',
    "deny_unknown_fields",
  ])
    require(family, marker, "sealed quantity-free contract");
  for (const marker of [
    "old_quantity:",
    "new_quantity:",
    "quantity: i32",
    "source_version:",
    "metadata:",
  ])
    forbid(
      family,
      marker,
      "no snapshot, receipt or Product revision impersonation",
    );
  require(sources.wrapper, "InventoryReservation(InventoryReservationEvent)", "canonical typed wrapper");
  forbid(sources.root, "InventoryReservationEvent", "root family unchanged");
  require(sources.registry, ".or_else(|| inventory_reservation_event_schema(event_type))", "registered lookup");
  require(sources.registry, ".chain(INVENTORY_RESERVATION_EVENT_SCHEMAS.iter())", "registered digest input");
  for (const marker of [
    "quantity_tenant(context, operation)",
    "event_actor_id(context)",
    "variant.tenant_id != tenant_id",
    "variant.variant_id.is_nil()",
    "variant.product_id.is_nil()",
    "InventoryReservationEvent::Changed",
    "events.publish_contract_in_tx(",
  ])
    require(publication, marker, "current-context owner publication");
  for (const marker of [
    "DomainEvent::InventoryUpdated",
    "ProductIndexRefreshEvent",
    "StockEventPlan",
    "serde_json",
    "OutboxEventWriter",
    "sys_events",
    "saturating_",
  ])
    forbid(
      publication,
      marker,
      "single canonical quantity-free owner publisher",
    );
  require(sources.actor, "PortActorKind::Service | PortActorKind::System => Ok(None)", "no fabricated service users");
  forbid(
    runtime(sources.adoption),
    "ReservationEventPlan",
    "adoption is binding-only",
  );

  // Product owns the proof. The publisher validates the reference instead of
  // re-reading Product through an Inventory-owned SQL query.
  const refs = runtime(sources.productReferences);
  const productTenant = "product::Column::TenantId.eq(tenant_id)";
  require(body(refs, "variant_info_query"), "product_variant::Column::TenantId.eq(tenant_id)", "Variant tenant ownership");
  require(body(refs, "product_in_tenant"), productTenant, "locked reference parent tenant ownership");
  const joined = body(refs, "tenant_owned_variant_info_query");
  require(joined, "variant_info_query(tenant_id, variant_id).inner_join(product::Entity)", "nonlocking joined Variant/parent proof");
  require(joined, productTenant, "nonlocking reference parent tenant ownership");
  require(body(refs, "find_variant_reference_in_conn"), "read_variant_reference(conn, tenant_owned_variant_info_query(tenant_id, variant_id))", "Product nonlocking proof is actually called");
  const locked = body(refs, "lock_variant_reference_with_parent_proof_in_tx");
  require(locked, "product_in_tenant(tenant_id, variant.product_id)", "lock path proves the original parent");
  before(locked, "if parent_id != Some(variant.product_id)", "Ok(VariantLockLookup::Found(variant))", "do not admit a missing or foreign parent");
  require(body(sources.selectedReference, "read_variant_reference_in_tx"), "require_native_reference()?", "native readers require selected Product authority");
  require(body(sources.productReferenceAdapter, "read_variant_reference_in_tx"), "find_variant_reference_in_conn( txn, tenant_id, variant_id, )", "native Product owner still performs the actual nonlocking query");
  require(body(sources.selectedReference, "find_variant_info_for_reservation"), "lock_variant_reference_in_tx(txn, tenant_id, variant_id)", "Inventory locks through the selected Product contract");
  require(body(sources.selectedReference, "lock_variant_reference_in_tx"), "verify_native_reference(tenant_id, variant_id, variant)?", "selected Variant scope is verified");
  require(body(sources.productReferenceAdapter, "lock_variant_reference_in_tx"), "lock_variant_reference_with_parent_proof_in_tx( txn, tenant_id, variant_id, )", "Inventory locks through Product owner");

  const service = runtime(sources.service);
  require(body(service, "load_variant"), "read_variant_reference_in_tx(conn, tenant_id, variant_id)", "native release reads selected Product proof in transaction");
  require(body(sources.productReferenceAdapter, "read_variant_reference_in_tx"), "find_variant_reference_in_conn( txn, tenant_id, variant_id, )", "identity release reads the Product-owned nonlocking proof in transaction");
  for (const name of ["reserve", "release_reservation_quantity"]) {
    require(service, new RegExp(
      `pub async fn ${name}\\(\\s*&self,\\s*context: &PortContext,`,
    ), "native context required");
    const method = body(service, name);
    before(
      method,
      "if quantity == 0",
      "ReservationEventPlan::prepare",
      "zero has no new publication dependency",
    );
    before(
      method,
      name === "reserve"
        ? "find_variant_info_for_reservation(&txn, tenant_id, variant_id)"
        : "self.load_variant(&txn, tenant_id, variant_id)",
      "ReservationEventPlan::prepare",
      "native movement requires Product ownership proof",
    );
    const movement = method.slice(method.indexOf("let event_plan"));
    before(
      movement,
      "event_plan.publish(&txn, self.event_bus(), &self.product_availability)",
      "txn.commit()",
      "fact in the same owner transaction",
    );
  }
  const quantity = sources.ports.slice(
    sources.ports.indexOf("impl InventoryReservationPort for"),
    sources.ports.indexOf("impl InventoryReservationIdentityPort for"),
  );
  require(body(
    quantity,
    "reserve_inventory",
  ), ".reserve(&context, request.variant_id, request.quantity)", "quantity actor/context forwarding");
  require(body(
    quantity,
    "release_inventory_reservation",
  ), ".release_reservation_quantity(&context, request.variant_id, request.quantity)", "quantity actor/context forwarding");
  const identity = sources.ports.slice(
    sources.ports.indexOf("impl InventoryReservationIdentityPort for"),
  );
  for (const name of [
    "reserve_inventory_by_identity",
    "release_inventory_by_identity",
  ]) {
    const method = body(identity, name);
    before(
      method,
      name === "reserve_inventory_by_identity"
        ? "existing_reservation_snapshot("
        : "if reservation.deleted_at.is_some()",
      "ReservationEventPlan::prepare",
      "identity replay precedes new dependencies",
    );
    before(
      method,
      name === "reserve_inventory_by_identity"
        ? "find_variant_info_for_reservation(&txn, tenant_id, request.variant_id)"
        : "read_variant_reference_in_tx(&txn, tenant_id, request.variant_id)",
      "ReservationEventPlan::prepare",
      "identity movement requires Product ownership proof",
    );
    if (name === "release_inventory_by_identity") {
      before(
        method,
        "load_inventory_item_for_update(&context, owner_operation, &txn, request.variant_id)",
        ".filter(reservation_item::Column::InventoryItemId.eq(item.id))",
        "release resolves and locks the expected Inventory item first",
      );
      before(
        method,
        ".filter(reservation_item::Column::InventoryItemId.eq(item.id))",
        "ReservationEventPlan::prepare",
        "release scopes its identity to that item before stock movement",
      );
    }
    const movement = method.slice(method.indexOf("let event_plan"));
    before(
      movement,
      "event_plan.publish(&txn, &self.events, &self.product)",
      "txn.commit()",
      "identity movement and fact are atomic",
    );
  }
  for (const marker of [
    "checked_add(request.quantity)",
    ".exec_without_returning(&txn)",
    "*affected != 1",
    "updated.rows_affected != 1",
  ])
    require(identity, marker, "verified fresh effects before publication");
  require(sources.native, "rustok_api::PortActor::user(actor_id.to_string())", "current authenticated native actor");
  require(sources.native, "reservation_write_context(", "native context mapping");
  require(body(
    sources.ports,
    "available_quantity",
  ), "crate::services::inventory::checked_available_quantity(&levels)", "one signed checked owner evaluator");
  forbid(
    runtime(sources.ports),
    ".saturating_sub(",
    "identity results cannot clamp negative availability",
  );
  const selected = body(sources.transactional, "publish_contract_in_tx_with_envelope_id");
  require(selected, "build_contract_envelope(tenant_id, actor_id, None, event)", "canonical sealed construction");
  require(selected, "self.write_contract_envelope_in_tx(txn, envelope)", "selected transactional persistence");

  const core = runtime(sources.core);
  for (const marker of [
    "Weak::upgrade",
    "Arc::downgrade(&state)",
    "try_acquire_owned()",
    "max_concurrent > Semaphore::MAX_PERMITS",
    "handlers.is_empty()",
    "handler.handle_contract(envelope).await",
    "impl Drop for ContractListenerRegistration",
  ])
    require(core, marker, "acknowledged bounded local delivery");
  for (const marker of [
    "InventoryReservation",
    "broadcast::channel",
    "mpsc::",
    "serde_json",
    "OutboxEventWriter",
    "tokio::spawn",
  ])
    forbid(
      core,
      marker,
      "domain-neutral delivery, not a second queue/pipeline",
    );
  const deliver = body(core, "deliver");
  before(
    deliver,
    "handle_sealed_handler(handler.as_ref(), envelope).await?",
    "self.require_active() }",
    "handler failure is not acknowledgement",
  );
  require(body(core, "handle_sealed_handler"), "result }).catch_unwind().await.map_err(", "return handler failure and fail closed on unwind");
  before(
    body(core, "publish_contract_envelope"),
    "state.deliver(&envelope).await?",
    "self.record_contract_published(&envelope)",
    "record delivery only after handler completion",
  );
  require(sources.memory, "self.bus.publish_contract_envelope(envelope).await", "actual Memory transport delivery");
  require(sources.handler, "start_with_contract_delivery", "explicit registered consumer opt-in");
  require(sources.handler, "self.config.max_queue_depth > Semaphore::MAX_PERMITS", "invalid queue bounds refuse before binding");
  require(sources.handler, "let _contract_registration = registration", "binding follows task abort/unwind");
  require(sources.dispatcher, "dispatcher.start_with_contract_delivery()?", "production module listener startup");
  // The old same-call fanout survives only as a test adapter. Production
  // publishes to Iggy and settles independent durable module obligations.
  require(body(sources.factory, "prepare_event_runtime"), "rustok_events_module::prepare_event_graph(", "host delegates production route selection to Events");
  const legacy = body(sources.hostIggy, "prepare_sql");
  require(legacy, "historical_factory.historical_route(", "Events selects the production broker and module consumer");
  require(legacy, "resources.push(Arc::new(module_delivery))", "Events returns the selected consumer as a typed resource");
  require(sources.factory, "ctx.shared_insert_event_resource(resource)", "consumer config is registered at startup");
  require(body(sources.factory, "publish_event_runtime"), "registration.publish(ctx)", "resources are registered under the host publication fence");
  const route = body(sources.historicalRoute, "historical_route");
  before(route, "OutboxRelay::new_broker_only(db.clone(), target.clone())", ".with_delivery_route(identity.target.clone())", "relay dispatch is broker-only on the selected route");
  require(route, "let delivery = NativeHistoricalRoute { db: db.clone(), identity: identity.clone(), target,", "consumer uses the same broker route");
  require(body(sources.broker.slice(sources.broker.indexOf("impl EventTransport for IggyBrokerDelivery")), "publish_contract"),
    "require_broker_only_route(&self.route)?; self.publisher.publish( envelope.id(), false, true, self.publisher.broker().publish_contract(envelope),",
    "broker publishes the original sealed identity with a checkpoint");
  require(body(sources.iggyWorker, "open"), "delivery.open(&scope).await", "worker uses selected cursor");
  require(body(sources.historicalRoute, "open"), "IggyModuleDelivery::open_with_delivery( self.db.clone(), &self.target,", "worker opens the registered broker route");
  const open = body(sources.iggyConsumer, "open_with_delivery");
  require(open, "AcknowledgedModuleDelivery::new(listeners)?", "consumer uses the acknowledged module dispatcher");
  before(open, "DeliveryReceipts::register(", "open_persistent_contract_consumer_group(", "durable obligations before consuming");
  const register = body(sources.iggyConsumer, "register");
  require(register, "register_route_obligations(&[&handler_key, &cursor_key], event_types, route)", "durable obligations for both effects and cursor");
  const consume = body(sources.iggyConsumer, "process_delivery");
  require(consume, "SysEvents::find_by_id(consumed.envelope.id())", "read the canonical event by original identity");
  before(consume, "verify_completed_event(", "self.group.acknowledge(&consumed).await?", "do not acknowledge a missing source without exact completed evidence");
  before(consume, "verify_source(&self.format, &source, &consumed.envelope)?", "let event = consumed.envelope.clone()", "validate the canonical envelope before dispatch");
  require(consume, "self.delivery.publish_contract(event)", "dispatch the verified original envelope");
  require(consume, "(consumed.partition, offset), effects, self.group.acknowledge(&consumed),", "settle the original broker cursor only through durable receipts");
  const settle = body(sources.iggyConsumer, "settle");
  before(settle, "process.await?", ".prepare_position(", "handler failure leaves cursor and obligations pending");
  before(settle, ".prepare_position(", "commit_offset.await?", "durable completion proof precedes broker ACK");
  before(settle, "commit_offset.await?", ".settle_position(", "broker ACK precedes marking local cursor settled");
  for (const key of ["generation", "gate", "artifacts"])
    require(sources[
      key
    ], ".publish_contract(envelope).await", "real wrapper typed forwarding");
  require(body(
    sources.artifacts,
    "project_contract",
  ), "self.project_source(", "artifact subscriptions are not silently skipped");
  require(body(
    sources.artifacts,
    "project_contract",
  ), "event_id: envelope.id()", "artifact dedupe retains the original identity");

  const ingestion = sources.ingestion.slice(
    sources.ingestion.indexOf("impl EventHandler for SearchIngestionHandler"),
  );
  require(body(
    ingestion,
    "handles_contract",
  ), "ContractEventPayload::InventoryReservation", "explicit Search consumer");
  require(body(
    ingestion,
    "handle_contract",
  ), ".upsert_product(envelope.tenant_id(), *product_id)", "authoritative Search refetch");
  const lock = body(sources.projector, "begin_product_transaction");
  for (const marker of [
    "IsolationLevel::ReadCommitted",
    "pg_advisory_xact_lock",
    "rustok-search:products:{tenant_id}",
  ])
    require(lock, marker, "serialize refresh before fresh source reads");
  for (const name of [
    "upsert_product",
    "rebuild_product_scope",
    "delete_product",
  ])
    require(body(
      sources.projector,
      name,
    ), "begin_product_transaction(tenant_id)", "all Search product-scope writes coordinate");
  require(sources.projector, "SUM(il.stocked_quantity::bigint - il.reserved_quantity::bigint)", "signed refetch arithmetic");
  require(sources.target, '#[path = "inventory_reservation_events.rs"]', "registered regression child");
  if ((sources.persistence.match(/#\[tokio::test\]/g) ?? []).length !== 15)
    failures.push(
      "15 native persistence definitions must remain registered, not claimed executed",
    );
  if ((sources.companion.match(/^test\(/gm) ?? []).length < 10)
    failures.push(
      "at least the 10 historical Node definitions must remain registered",
    );
  const evidence = JSON.parse(sources.evidence);
  if (
    evidence.compiled !== false ||
    evidence.sql_executed !== false ||
    evidence.runtime_certified !== false ||
    evidence.step8_complete !== false ||
    evidence.generic_index_complete !== false
  )
    failures.push(
      "source evidence must not claim compilation, runtime, Index or step-8 completion",
    );
  if (
    evidence.source_regressions?.rust_definition_count !== 34 ||
    evidence.source_regressions?.rust_executed !== 0 ||
    evidence.source_regressions?.node_definition_count !== 10 ||
    evidence.source_regressions?.node_executed !== 0
  )
    failures.push(
      "34 Rust/10 Node source-only regression counts must remain honest",
    );
  if (
    evidence.schema_digest?.regenerated !== false ||
    evidence.schema_digest?.artifact_modified !== false
  )
    failures.push(
      "this source handoff has no Rust-generated digest evidence; do not hand-author the artifact",
    );
  return {
    failures,
    source_only: true,
    compiled: false,
    tests_executed: false,
    sql_executed: false,
    step8_complete: false,
  };
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const result = verifyInventoryReservationEvents();
  if (result.failures.length) {
    for (const failure of result.failures) console.error(`✖ ${failure}`);
    process.exitCode = 1;
  } else {
    console.log(
      "✔ Inventory reservation fact/delivery source contract; source guard does not certify runtime, SQL, broker delivery or step 8",
    );
  }
}
