import fs from "node:fs";
import path from "node:path";
import process from "node:process";

export class CommerceOrderIdentityBoundaryError extends Error {
  constructor(message) {
    super(message);
    this.name = "CommerceOrderIdentityBoundaryError";
  }
}

const defaultRoot = process.cwd();

export function verifyCommerceOrderIdentityBoundary({ root = defaultRoot } = {}) {
  const files = {
    creation: "crates/modules/rustok-commerce/src/services/checkout_order_creation.rs",
    compensation: "crates/modules/rustok-commerce/src/services/checkout_compensation_owner_ports.rs",
    checkoutJournal: "crates/modules/rustok-commerce/src/services/checkout_operation.rs",
    adoption: "crates/modules/rustok-commerce/src/services/checkout_inventory_order_adoption.rs",
    paidSweep: "crates/modules/rustok-commerce/src/services/paid_order_create_label_sweep.rs",
    paidAdmission: "crates/modules/rustok-order/ports/src/paid_order_admission.rs",
    paidAdmissionOwner: "crates/modules/rustok-order/src/paid_order_admission.rs",
    worker: "apps/server/src/services/paid_order_label_worker.rs",
    host: "apps/server/src/services/module_event_dispatcher.rs",
    compensationOwner: "crates/modules/rustok-order/src/checkout_compensation.rs",
    orderNative: "crates/modules/rustok-order/src/ports.rs",
    identityJournal: "crates/modules/rustok-order/src/services/checkout_identity.rs",
    orderPorts: "crates/modules/rustok-order/ports/src/checkout.rs",
    orderRegistry: "crates/modules/rustok-order/contracts/order-fba-registry.json",
  };
  const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
  const creation = read(files.creation);
  const compensation = read(files.compensation);
  const orderPorts = read(files.orderPorts);
  const registry = JSON.parse(read(files.orderRegistry));
  const failures = [];

  for (const [name, source] of [
    [files.creation, creation],
    [files.compensation, compensation],
  ]) {
    if (/\bFROM\s+orders\b/i.test(source)) {
      failures.push(`${name}: direct orders SQL is forbidden`);
    }
    if (source.includes("find_order_id_by_operation")) {
      failures.push(`${name}: legacy local order lookup helper is forbidden`);
    }
    if (/\border\s*\.\s*metadata\b/.test(source)) {
      failures.push(`${name}: order metadata identity reads are forbidden`);
    }
    for (const marker of [
      ...(name === files.creation
        ? ["CheckoutOrderIdentityPort", "ReadCheckoutOrderIdentityByOperationRequest", "rustok_order_ports"]
        : ["CheckoutOrderCompensationPort", "compensate_checkout_order("]),
    ]) {
      if (!source.includes(marker)) failures.push(`${name}: missing ${marker}`);
    }
  }

  for (const marker of [
    "trait CheckoutOrderIdentityPort",
    "async fn read_by_operation(",
    "async fn read_by_cart(",
    "async fn bind(",

  ]) {
    if (!orderPorts.includes(marker)) {
      failures.push(`${files.orderPorts}: missing ${marker}`);
    }
  }

  for (const [file, markers] of [
    [files.compensationOwner, ["CheckoutOrderIdentityPort", "ReadCheckoutOrderIdentityByOperationRequest", ".read_by_operation("]],
    [files.orderNative, ["pub use rustok_order_ports::{", "OrderCheckoutIdentityJournal", "checkout_identity_snapshot"]],
    [files.identityJournal, ["order_checkout_identity::Entity"]],
  ]) {
    const source = read(file);
    for (const marker of markers) if (!source.includes(marker)) failures.push(`${file}: missing ${marker}`);
  }
  if (orderPorts.includes("adopt_legacy(") || read(files.orderNative).includes("pub trait CheckoutOrderIdentityPort")) {
    failures.push("Order checkout identity must have just one defining portable contract, with no legacy adoption operation");
  }

  const journal = read(files.checkoutJournal);
  const adoption = read(files.adoption);
  const sweep = read(files.paidSweep);
  for (const [file, source, markers] of [
    [files.checkoutJournal, journal, [
      "order_identity_reads: Option<Arc<dyn CheckoutOrderIdentityPort>>",
      "order_identity_reads: None",
      ".read_by_operation(",
      "identity.source_cart_id == Some(operation.cart_id)",
      "identity.order_id == order_id",
      "identity.checkout_operation_id == operation.id",
      "identity.snapshot_hash.as_deref() == Some(snapshot_hash)",
      "update.filter(binding.is_null())",
      "update.filter(binding.eq(order_id))",
    ]],
    [files.adoption, adoption, ["verify_order_binding(&operation, order.id)", "adopt_rows(", ".with_order_identity_read_port("]],
    [files.paidSweep, sweep, ["PaidOrderAdmissionReadPort", ".read_paid_order_admission(", "validate_paid_order_admission_snapshot("]],
    [files.paidAdmission, read(files.paidAdmission), ["trait PaidOrderAdmissionReadPort", "PAID_ORDER_ADMISSION_BATCH_LIMIT", "paid.is_subset(&requested)"]],
    [files.paidAdmissionOwner, read(files.paidAdmissionOwner), ["filter_paid_order_ids_with_db(", "PAID_ORDER_ADMISSION_ACTOR", "PortCallPolicy::read()"]],
    [files.worker, read(files.worker), ["extensions.get::<Option<Admission>>()", "PaidOrderCreateLabelSweepService::new(admission, port)"]],
    [files.host, read(files.host), ["select_paid_order_admission(", "extensions.get::<Option<PaidOrderAdmission>>()", "binding.paid_order_admission()"]],
  ]) {
    for (const marker of markers) if (!source.includes(marker)) failures.push(`${file}: missing ${marker}`);
  }
  for (const [file, source] of [[files.checkoutJournal, journal], [files.adoption, adoption], [files.paidSweep, sweep]]) {
    for (const retired of ["OrderService::", "order_exists_for_tenant_with_db", "filter_paid_order_ids_with_db", "validate_order_provenance("]) {
      if (source.includes(retired)) failures.push(`${file}: forbidden native lookup or obsolete metadata proof ${retired}`);
    }
  }
  if (adoption.indexOf("verify_order_binding(&operation, order.id)") >= adoption.indexOf("self.adopt_rows(")) failures.push("Order identity proof must precede Inventory adoption");

  const identityPort = registry.ports?.find(
    (port) => port.name === "CheckoutOrderIdentityPort",
  );
  if (!identityPort) {
    failures.push(`${files.orderRegistry}: CheckoutOrderIdentityPort is not registered`);
  } else {
    for (const operation of ["read_by_operation", "read_by_cart", "bind"]) {
      if (!identityPort.operations?.includes(operation)) {
        failures.push(`${files.orderRegistry}: missing ${operation}`);
      }
    }
  }

  if (failures.length > 0) {
    throw new CommerceOrderIdentityBoundaryError(failures.join("\n"));
  }

  return {
    checked_files: Object.values(files),
    status: "ok",
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const result = verifyCommerceOrderIdentityBoundary();
    console.log(JSON.stringify(result, null, 2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
