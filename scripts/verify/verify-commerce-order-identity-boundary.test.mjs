import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  CommerceOrderIdentityBoundaryError,
  verifyCommerceOrderIdentityBoundary,
} from "./verify-commerce-order-identity-boundary.mjs";

const writeFixture = ({ creation, compensation }) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rustok-order-identity-guard-"));
  const files = {
    creation: "crates/modules/rustok-commerce/src/services/checkout_order_creation.rs",
    compensation: "crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs",
    journal: "crates/modules/rustok-commerce/src/services/checkout_operation.rs",
    adoption: "crates/modules/rustok-commerce/src/services/checkout_inventory_order_adoption.rs",
    sweep: "crates/modules/rustok-commerce/src/services/paid_order_create_label_sweep.rs",
    admission: "crates/modules/rustok-order/ports/src/paid_order_admission.rs",
    admissionOwner: "crates/modules/rustok-order/src/paid_order_admission.rs",
    worker: "apps/server/src/services/paid_order_label_worker.rs",
    host: "apps/server/src/services/module_event_dispatcher.rs",
    compensationOwner: "crates/modules/rustok-order/src/checkout_compensation.rs",
    orderNative: "crates/modules/rustok-order/src/ports.rs",
    identityJournal: "crates/modules/rustok-order/src/services/checkout_identity.rs",
    ports: "crates/modules/rustok-order/ports/src/checkout.rs",
    registry: "crates/modules/rustok-order/contracts/order-fba-registry.json",
  };
  for (const file of Object.values(files)) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
  }
  for (const [file, content] of [
    [files.journal, "order_identity_reads: Option<Arc<dyn CheckoutOrderIdentityPort>> order_identity_reads: None .read_by_operation( identity.source_cart_id == Some(operation.cart_id) identity.order_id == order_id identity.checkout_operation_id == operation.id identity.snapshot_hash.as_deref() == Some(snapshot_hash) update.filter(binding.is_null()) update.filter(binding.eq(order_id))"],
    [files.adoption, "verify_order_binding(&operation, order.id) self.adopt_rows( .with_order_identity_read_port("],
    [files.sweep, "PaidOrderAdmissionReadPort .read_paid_order_admission( validate_paid_order_admission_snapshot("],
    [files.admission, "trait PaidOrderAdmissionReadPort PAID_ORDER_ADMISSION_BATCH_LIMIT paid.is_subset(&requested)"],
    [files.admissionOwner, "filter_paid_order_ids_with_db( PAID_ORDER_ADMISSION_ACTOR PortCallPolicy::read()"],
    [files.worker, "extensions.get::<Option<Admission>>() PaidOrderCreateLabelSweepService::new(admission, port)"],
    [files.host, "select_paid_order_admission( extensions.get::<Option<PaidOrderAdmission>>() binding.paid_order_admission()"],
  ]) fs.writeFileSync(path.join(root,file), content);
  fs.writeFileSync(path.join(root, files.creation), creation);
  fs.writeFileSync(path.join(root, files.compensation), compensation);
  fs.writeFileSync(path.join(root, files.compensationOwner), "CheckoutOrderIdentityPort ReadCheckoutOrderIdentityByOperationRequest .read_by_operation(");
  fs.writeFileSync(path.join(root, files.orderNative), "pub use rustok_order_ports::{ OrderCheckoutIdentityJournal checkout_identity_snapshot");
  fs.writeFileSync(path.join(root, files.identityJournal), "order_checkout_identity::Entity");
  fs.writeFileSync(
    path.join(root, files.ports),
    "trait CheckoutOrderIdentityPort { async fn read_by_operation(); async fn read_by_cart(); async fn bind(); } order_checkout_identities",
  );
  fs.writeFileSync(
    path.join(root, files.registry),
    JSON.stringify({
      ports: [
        {
          name: "CheckoutOrderIdentityPort",
          operations: ["read_by_operation", "read_by_cart", "bind"],
        },
      ],
    }),
  );
  return root;
};

const compliantConsumer = [
  "CheckoutOrderIdentityPort",
  "ReadCheckoutOrderIdentityByOperationRequest",
  "rustok_order_ports",
  "CheckoutOrderCompensationPort",
  "compensate_checkout_order(",
].join("\n");

test("accepts typed order identity consumers", () => {
  const root = writeFixture({
    creation: compliantConsumer,
    compensation: compliantConsumer,
  });
  assert.equal(verifyCommerceOrderIdentityBoundary({ root }).status, "ok");
});

test("rejects direct commerce order storage lookup", () => {
  const root = writeFixture({
    creation: `${compliantConsumer}\nSELECT id FROM orders`,
    compensation: compliantConsumer,
  });
  assert.throws(
    () => verifyCommerceOrderIdentityBoundary({ root }),
    CommerceOrderIdentityBoundaryError,
  );
});

test("rejects reintroduced legacy adoption on the public identity port", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: compliantConsumer });
  const contract = path.join(root, "crates/modules/rustok-order/ports/src/checkout.rs");
  fs.appendFileSync(contract, " async fn adopt_legacy();");
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /no legacy adoption/);
});

test("rejects a second defining native identity trait", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: compliantConsumer });
  const native = path.join(root, "crates/modules/rustok-order/src/ports.rs");
  fs.appendFileSync(native, " pub trait CheckoutOrderIdentityPort {}");
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /one defining portable contract/);
});

test("rejects a compensation path that omits the selected owner command", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: "CheckoutOrderCompensationPort" });
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /compensate_checkout_order/);
});

test("rejects native journal Order lookup", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: compliantConsumer });
  const file = path.join(root, "crates/modules/rustok-commerce/src/services/checkout_operation.rs");
  fs.appendFileSync(file, " OrderService::order_exists_for_tenant_with_db(");
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /forbidden native lookup/);
});

test("rejects paid label sweep that constructs native Order service", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: compliantConsumer });
  const file = path.join(root, "crates/modules/rustok-commerce/src/services/paid_order_create_label_sweep.rs");
  fs.appendFileSync(file, " OrderService::filter_paid_order_ids_with_db(");
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /forbidden native lookup/);
});

test("rejects journal without conditional write-once Order predicate", () => {
  const root = writeFixture({ creation: compliantConsumer, compensation: compliantConsumer });
  const file = path.join(root, "crates/modules/rustok-commerce/src/services/checkout_operation.rs");
  fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace("update.filter(binding.is_null())", "unguarded_update"));
  assert.throws(() => verifyCommerceOrderIdentityBoundary({ root }), /missing update.filter/);
});
