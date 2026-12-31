// Canonical checkout owner source model. The old mutable snapshot adapter
// has been removed; the retained snapshot reader and bound atomic handle
// are checked separately against their actual executable source.
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { forbidRawContextLogging, requireFactFields } from "./bounded-diagnostics.mjs";
import { rustFunctionBody } from "../verify-cart-priced-write-context.mjs";

const files = {
  snapshot: "crates/modules/rustok-cart/src/checkout_snapshot.rs",
  atomic: "crates/modules/rustok-cart/src/atomic_checkout_port.rs",
  guard: "crates/modules/rustok-cart/src/atomic_checkout_guard.rs",
  publicAtomic: "crates/modules/rustok-cart/ports/src/atomic_checkout.rs",
  staged: "crates/modules/rustok-commerce/src/services/staged_checkout.rs",
  mounted: "crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs",
  ports: "crates/modules/rustok-cart/src/ports.rs",
  lib: "crates/modules/rustok-cart/src/lib.rs",
  checkout: "crates/modules/rustok-cart/src/services/cart/checkout.rs",
  tests: "crates/modules/rustok-cart/tests/cart_service_test.rs",
};
export const CART_CONTEXT_FACT_FIELDS = [
  "correlation_id_length", "tenant_id_length", "actor_kind", "actor_id_length",
  "claim_count", "role_count", "channel_present", "channel_length", "locale_length",
  "causation_id_present", "causation_id_length", "traceparent_present", "traceparent_length",
  "idempotency_key_present", "idempotency_key_length", "deadline_ms",
];
export const CART_PORT_ERROR_LOG_FIELDS = [
  "error_kind", "error_code_length", "error_message_present", "error_message_length", "retryable",
];
export const CART_SERVICE_ERROR_FACT_FIELDS = [
  "error_variant", "text_field_count", "text_total_length", "uuid_field_count",
  "uuid_non_nil_count", "opaque_payload_present",
];
export const CART_CHECKOUT_FILES = Object.values(files);

export function verifyCartCheckoutSource({ read, mode }) {
  const s = Object.fromEntries(Object.entries(files).map(([key, file]) => [key, read(file)]));
  const failures = [];
  const need = (text, markers, label) => {
    for (const marker of markers) if (!text.includes(marker)) failures.push(`${label}: missing ${marker}`);
  };
  const refuse = (text, markers, label) => {
    for (const marker of markers) if (text.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
  };
  const body = (text, name) => {
    const result = rustFunctionBody(text, name);
    if (!result) failures.push(`missing function ${name}`);
    return result;
  };
  const before = (text, first, second, label) => {
    if (text.indexOf(first) < 0 || text.indexOf(second) <= text.indexOf(first))
      failures.push(`${label}: ${first} must precede ${second}`);
  };
  const readSnapshot = body(s.snapshot, "read_checkout_snapshot");
  const portLog = body(s.snapshot, "log_cart_checkout_port_error");
  const serviceLog = body(s.snapshot, "log_cart_checkout_service_error");
  const boundPrepare = body(s.atomic, "prepare_bound_cart");
  const guardMap = body(s.guard, "map_atomic_checkout_error");
  const atomicImpl = s.atomic.slice(s.atomic.indexOf("impl CartCheckoutPort for AtomicCartCheckoutPort"));
  const guardedImpl = s.guard.slice(s.guard.indexOf("impl CartCheckoutPort for GuardedAtomicCartCheckoutPort"));
  const operations = [
    ["read_cart_checkout_snapshot", "PortCallPolicy::read()", "READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION"],
    ["update_cart_checkout_context", "require_write_semantics()", "UPDATE_ATOMIC_CART_CHECKOUT_CONTEXT_OPERATION"],
    ["begin_cart_checkout", "require_write_semantics()", "BEGIN_ATOMIC_CART_CHECKOUT_OPERATION"],
    ["complete_cart_checkout", "require_write_semantics()", "COMPLETE_ATOMIC_CART_CHECKOUT_OPERATION"],
    ["release_cart_checkout", "require_write_semantics()", "RELEASE_ATOMIC_CART_CHECKOUT_OPERATION"],
  ];
  // These invariants underpin all four source checks.
  refuse(s.snapshot, ["InProcessCartCheckoutPort", "pub trait CartCheckoutPort", "merge_checkout_order_metadata", ".abandon_cart(", ".complete_cart(", ".prepare_checkout("], "retired mutable snapshot adapter");
  refuse(s.ports, ["impl CartCheckoutPort for crate::CartService", "impl CartPromotionPort for crate::CartService", "pub fn in_process_cart_checkout_port", "pub fn in_process_cart_promotion_port"], "unguarded owner bypass");
  refuse(s.lib, ["pub mod atomic_checkout_port;", "pub mod checkout_snapshot;", "InProcessCartCheckoutPort"], "unwrapped executor export");
  need(s.lib, ["pub use rustok_cart_ports::{", "AtomicCartCheckoutHandle", "pub use promotion_guard::guarded_cart_promotion_port as in_process_cart_promotion_port"], "selected guarded composition");
  need(s.publicAtomic, ["pub trait AtomicCartCheckoutHandle", "pub trait StorefrontCheckoutAdmissionPort", "pub handle: Arc<dyn AtomicCartCheckoutHandle>", "snapshot.cart.tenant_id != tenant_id", "snapshot.cart.id != cart_id", "snapshot.locked != (status == Some(CartStatus::CheckingOut))"], "portable admitted checkout proof");
  need(s.guard, ["impl AtomicCartCheckoutHandle for GuardedAtomicCartCheckoutHandle", "impl StorefrontCheckoutAdmissionPort for NativeStorefrontCheckoutAdmission", "impl AdmittedStorefrontCheckoutCart for NativeAdmittedStorefrontCheckoutCart"], "single native owner");
  refuse(s.guard, ["bind_in_process_atomic_cart_checkout(", "pub fn shipping_runtime("], "retired unbound helper");
  need(s.staged, ["validate_atomic_checkout_snapshot(&prepared, tenant_id, claimed.cart_id)", "validate_atomic_checkout_snapshot(&snapshot, tenant_id, input.cart_id)", '"cart.atomic_checkout_snapshot_mismatch"'], "consumer validates owner proof");
  need(s.mounted, [".selected_cart_checkout_admission()", "cart.tenant_id != tenant_id || cart.id != cart_id", "cart_binding.atomic.handle.cart_id() != cart_id"], "selected admission");
  refuse(s.mounted, [".admit_storefront_checkout_cart(runtime.db_clone()", "in_process_atomic_cart_checkout_port("], "no synthesized native admission");
  need(readSnapshot, [".get_cart(tenant_id, cart_id)", ".and_then(snapshot_from_cart)"], "snapshot materialization");
  need(boundPrepare, [".prepare_checkout_with_pricing(", "allow_existing_lock"], "single active preparation");
  refuse(boundPrepare, [".begin_checkout(", ".update_context("], "split preparation");
  refuse(body(atomicImpl, "begin_cart_checkout"), ["prepare_bound_cart("], "unclaimed bound port cannot prepare");
  need(body(atomicImpl, "begin_cart_checkout"), ["stored_snapshot(", "cart.checkout_not_locked"], "bound begin only adopts");
  refuse(body(atomicImpl, "update_cart_checkout_context"), [".update_context("], "bound context immutable");
  need(body(atomicImpl, "update_cart_checkout_context"), ["cart.checkout_context_locked"], "bound context refusal");
  if (mode === "admission") {
    const admission = body(s.snapshot, "require_cart_checkout_read_admission");
    need(admission, [".require_policy(PortCallPolicy::read())", "inspect_err(|error|", "log_cart_checkout_admission_rejection"], "read policy");
    before(readSnapshot, "require_cart_checkout_read_admission", "parse_tenant_id", "snapshot admission before scope");
    need(body(s.snapshot, "log_cart_checkout_admission_rejection"), ["log_cart_checkout_port_error(context, owner_operation, admission_phase, error)"], "same bounded rejection");
    for (const [name, policy, operation] of operations) {
      const actual = body(atomicImpl, name);
      before(actual, policy, "parse_port_tenant_id", name);
      need(actual, ["ensure_cart_id(request.cart_id)", policy], name);
      need(body(guardedImpl, name), ["map_atomic_checkout_error(", operation, ".await"], name + " bounded wrapper");
    }
    need(portLog, ["tracing::error!(", "tracing::warn!(", "PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation", "owner_operation,", "phase,"], "typed read severity");
    requireFactFields(failures, portLog, CART_CONTEXT_FACT_FIELDS, "admission facts");
    requireFactFields(failures, portLog, CART_PORT_ERROR_LOG_FIELDS, "admission error facts");
    forbidRawContextLogging(failures, admission, "read admission");
    forbidRawContextLogging(failures, portLog, "read rejection");
  }
  if (mode === "local") {
    need(readSnapshot, ["cart.cart_id_nil", "map_cart_checkout_local_port_error(", '"snapshot_from_cart"'], "local read failure");
    const local = body(s.snapshot, "map_cart_checkout_local_port_error");
    need(local, ["log_cart_checkout_port_error(context, owner_operation, local_operation, &error)", "error"], "local mapper preserves typed error");
    for (const name of ["snapshot_from_cart", "cart_snapshot_hash", "projection_hash", "normalize_snapshot_value", "canonicalize_json"]) body(s.snapshot, name);
    need(s.snapshot, ["fn canonical_json_is_independent_of_object_key_order()", "fn snapshot_normalization_removes_volatile_projection_fields()"], "retained hash regression tests");
    need(body(s.atomic, "prepare"), ["snapshot_from_cart(cart)"], "materialize exact owner response");
    refuse(body(s.atomic, "prepare"), ["read_checkout_snapshot("], "no second mutable-state read after prepare");
    need(body(s.atomic, "require_snapshot_scope"), ["snapshot.cart.tenant_id != tenant_id", "snapshot.cart.id != cart_id", "PortError::not_found"], "exact frozen snapshot proof");
    before(body(s.atomic, "stored_snapshot"), "require_snapshot_scope", "Ok(state.clone())", "no foreign cached snapshot");
    requireFactFields(failures, portLog, CART_CONTEXT_FACT_FIELDS, "local context facts");
    requireFactFields(failures, portLog, CART_PORT_ERROR_LOG_FIELDS, "local error facts");
    forbidRawContextLogging(failures, local, "local error mapper");
  }
  if (mode === "service") {
    need(readSnapshot, ["map_cart_checkout_service_error(", "READ_CHECKOUT_SNAPSHOT_OPERATION", '"get_cart"'], "read service attribution");
    const mapper = body(s.snapshot, "map_cart_checkout_service_error");
    need(mapper, ["CartError::Validation", "CartError::Database(_)", "CartError::PricingContextChanged", "CartError::TaxBoundary", "CartError::ShippingBoundary", "log_cart_checkout_service_error(", "cart_error_to_port_error(error)"], "typed service classification");
    before(mapper, "log_cart_checkout_service_error", "cart_error_to_port_error(error)", "service diagnostic before public map");
    requireFactFields(failures, serviceLog, CART_CONTEXT_FACT_FIELDS, "service context facts");
    requireFactFields(failures, serviceLog, CART_SERVICE_ERROR_FACT_FIELDS, "service error facts");
    need(serviceLog, ["tracing::error!(", "tracing::warn!(", "technical_failure"], "service severity");
    forbidRawContextLogging(failures, serviceLog, "snapshot service diagnostics");
    need(body(atomicImpl, "complete_cart_checkout"), [".complete_cart("], "owner completion");
    const release = body(atomicImpl, "release_cart_checkout");
    need(release, [".release_checkout("], "owner release");
    refuse(release, [".abandon_cart("], "no alternate abandonment");
    need(guardMap, ["tracing::error!(", "tracing::warn!(", "owner_code_length", "owner_message_length", "PortError::new(kind, code, public_message, retryable)"], "bounded atomic public mapping");
    refuse(guardMap, ["error = ?error", "owner_code = %error.code", "error.message.clone()"], "raw atomic payload");
    forbidRawContextLogging(failures, guardMap, "atomic diagnostics");
  }
  if (mode === "tenant") {
    const parser = body(s.snapshot, "parse_tenant_id");
    need(parser, ["Uuid::parse_str", "tenant_id.is_nil()", "cart.tenant_id_invalid", "cart.tenant_id_nil", "tracing::warn!("], "snapshot exact tenant proof");
    requireFactFields(failures, parser, CART_CONTEXT_FACT_FIELDS, "tenant context facts");
    requireFactFields(failures, parser, CART_PORT_ERROR_LOG_FIELDS, "tenant error facts");
    forbidRawContextLogging(failures, parser, "snapshot tenant parser");
    const atomicParser = body(s.atomic, "parse_port_tenant_id");
    need(atomicParser, ["Uuid::parse_str", "tenant_id.is_nil()", "cart.invalid_tenant_id"], "atomic tenant proof");
    need(body(s.atomic, "require_snapshot_scope"), ["snapshot.cart.tenant_id != tenant_id", "snapshot.cart.id != cart_id", "PortError::not_found"], "cached snapshot scope");
    for (const operation of ["prepare", "read_snapshot"]) {
      const handle = body(s.atomic, operation);
      before(handle, "tenant_id.is_nil()", "stored_snapshot(", operation);
      need(handle, ["require_snapshot_scope(&snapshot, tenant_id, self.prepare_request.cart_id)"], operation + " proof");
    }
    need(s.tests, [".prepare(foreign, true)", ".read_snapshot(foreign)", "PortErrorKind::NotFound"], "actual cross-tenant cache regression");
    forbidRawContextLogging(failures, guardMap, "atomic tenant mapping");
  }
  return failures;
}

export function runCartCheckoutSource(mode) {
  const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
  const root = configuredRoot ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`) : new URL("../../../", import.meta.url);
  const failures = verifyCartCheckoutSource({ read: file => readFileSync(new URL(file, root), "utf8"), mode });
  if (failures.length) {
    console.error(`Cart checkout ${mode} verification failed:
${failures.map(f => "✗ " + f).join("\n")}`);
    process.exit(Math.min(failures.length,255));
  }
  console.log(`✔ Cart checkout ${mode}: canonical guarded path and read-only snapshot proof`);
}
