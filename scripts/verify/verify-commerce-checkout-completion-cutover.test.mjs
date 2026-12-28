import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  CommerceCheckoutCompletionCutoverError,
  verifyCommerceCheckoutCompletionCutover,
} from "./verify-commerce-checkout-completion-cutover.mjs";

const stageFile =
  "crates/modules/rustok-commerce/src/services/checkout_order_stages.rs";
const ownerFailureFile =
  "crates/modules/rustok-commerce/src/services/checkout_order_owner_failure.rs";
const pipelineFile =
  "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline_owner_ports.rs";
const creationFile =
  "crates/modules/rustok-commerce/src/services/checkout_order_creation.rs";
const confirmationFile =
  "crates/modules/rustok-commerce/src/services/checkout_order_confirmation.rs";

const files = {
  [stageFile]: `
pub struct CheckoutOrderStageExecutor
order_projection: Arc<dyn CheckoutOrderProjectionReadPort>
pub async fn advance_to_payment_ready(
.reserve_and_checkpoint(
.create_pending_and_adopt(
.confirm_and_checkpoint(
pub async fn load_payment_ready_state(
.read_checkout_order(
ReadCheckoutOrderProjectionRequest {
fn order_read_context(
PortContext::new(
PortActor::system()
.with_causation_id(operation_id.to_string())
.with_deadline(Duration::from_secs(CHECKOUT_ORDER_READ_DEADLINE_SECONDS))
fn owner_read_failure(
CheckoutOrderBoundaryFailure::from_port_error(error)
failure.observe_port_error(context, owner_operation, stage)
pub fn bounded_failure(&self) -> Option<(&str, bool)>
pub fn plan_journal(&self)
`,
  [ownerFailureFile]: `
pub(crate) const CHECKOUT_ORDER_OWNER_BOUNDARY
pub(crate) struct CheckoutOrderDiagnosticError
formatter.write_str("redacted")
pub(crate) fn from_port_error(error: PortError) -> Self
pub(crate) fn observe_port_error(
owner_message_shape
owner_message_len
owner_kind = self.kind.label()
owner_code = %self.code
owner_retryable = self.retryable
error = ?diagnostic
"Checkout order request is invalid"
"Checkout order resource was not found"
"Checkout order state conflicts with the requested operation"
"Checkout order operation is not permitted"
"Checkout order service is temporarily unavailable"
"Checkout order operation could not be completed safely"
`,
  [pipelineFile]: `
self.order_stage
            .load_payment_ready_state
`,
  "crates/modules/rustok-commerce/src/services/checkout_inventory_order_adoption.rs": `
order.status_kind(),
OrderStatusKind::Pending | OrderStatusKind::Confirmed
adopt_and_checkpoint(
expected_stage: CheckoutOperationStage::InventoryReserved
`,
  [creationFile]: `
create_pending_checkout_order(
validate_checkout_order_creation_response(
checkout_order_request_hash(
validate_checkout_order_economics_response(
OrderBoundary {
fn owner_failure(
CheckoutOrderBoundaryFailure::from_port_error(error)
failure.observe_port_error(
pub fn bounded_failure(&self) -> Option<(&str, bool)>
`,
  [confirmationFile]: `
confirm_checkout_order(
validate_checkout_order_confirmation_response(
read_checkout_order(
OrderBoundary {
fn owner_failure(
CheckoutOrderBoundaryFailure::from_port_error(error)
failure.observe_port_error(
pub fn bounded_failure(&self) -> Option<(&str, bool)>
`,
  "crates/modules/rustok-order/src/checkout_order_recovery.rs": `
pub struct InProcessCheckoutOrderProjectionReadPort
CheckoutOrderIdentityPort
read_by_operation(
read_checkout_order(
identity.order_id != request.expected_order_id
identity.source_cart_id != Some(request.expected_cart_id)
validate_checkout_order_projection_response(
PortError::unavailable(
PortError::conflict(
`,
  "crates/modules/rustok-order/src/ports.rs": `
struct InProcessCheckoutCompletionPort
read_checkout_result_by_operation(
`,
  "crates/modules/rustok-order/ports/src/checkout.rs": `
trait CheckoutCompletionPort
trait CheckoutOrderProjectionReadPort
validate_checkout_order_projection_response(
`,
  "crates/modules/rustok-order/src/lib.rs": `
mod checkout_order_recovery;
pub use checkout_order_recovery::{
`,
};

function fixture(overrides = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "commerce-order-cutover-"));
  for (const [relative, content] of Object.entries({ ...files, ...overrides })) {
    const target = path.join(root, relative);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content);
  }
  return root;
}

test("accepts the bounded order-stage cutover", () => {
  const root = fixture();
  assert.equal(verifyCommerceCheckoutCompletionCutover({ root }).status, "ok");
});

test("rejects a restored legacy order-stage source", () => {
  const root = fixture({
    "crates/modules/rustok-commerce/src/services/checkout_order_stages_legacy.rs":
      "include!();\n",
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes("retired source must not return"),
  );
});

test("rejects a restored dead pipeline duplicate", () => {
  const root = fixture({
    "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline.rs": "\n",
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes(
        "crates/modules/rustok-commerce/src/services/checkout_stage_pipeline.rs: retired source must not return",
      ),
  );
});

test("rejects a stage that owns the order service", () => {
  const root = fixture({
    [stageFile]: `${files[stageFile]}\norder_service: OrderService,\n`,
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes("forbidden OrderService"),
  );
});

test("rejects a raw owner error interpolation in the stage", () => {
  const root = fixture({
    [stageFile]: `${files[stageFile]}\n        format!("failed: {err}")\n`,
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes("forbidden : {err}"),
  );
});

test("rejects a raw owner error field in the creation executor", () => {
  const root = fixture({
    [creationFile]: `${files[creationFile]}\n    Order(#[from] OrderError),\n`,
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes("forbidden Order(#[from] OrderError)"),
  );
});

test("rejects a pipeline-owned OrderService", () => {
  const root = fixture({
    [pipelineFile]: `${files[pipelineFile]}\nOrderService\n`,
  });
  assert.throws(
    () => verifyCommerceCheckoutCompletionCutover({ root }),
    (error) =>
      error instanceof CommerceCheckoutCompletionCutoverError &&
      error.message.includes("forbidden OrderService"),
  );
});

test("rejects reinstated recovery writer", () => {
  const recovery = "crates/modules/rustok-order/src/checkout_order_recovery.rs";
  const root = fixture({ [recovery]: files[recovery] + "\nrecover_existing_checkout(" });
  assert.throws(() => verifyCommerceCheckoutCompletionCutover({root}), /forbidden recover_existing_checkout/);
});

test("rejects direct native Order creation", () => {
    const root = fixture({ [creationFile]: files[creationFile] + "\nOrderService::new(db, events)" });
    assert.throws(() => verifyCommerceCheckoutCompletionCutover({root}), /forbidden OrderService/);
});
