// A published port and its embedded adapter are separate sources of one boundary.
const contracts = new Map([
  ['rustok-order/src/admin_command.rs', 'rustok-order/ports/src/admin_command.rs'],
  ['rustok-order/src/order_read.rs', 'rustok-order/ports/src/order_read.rs'],
  ['rustok-order/src/post_order_command.rs', 'rustok-order/ports/src/post_order_command.rs'],
  ['rustok-payment/src/admin_collection_command.rs', 'rustok-payment/ports/src/admin_collection_command.rs'],
  ['rustok-payment/src/admin_read.rs', 'rustok-payment/ports/src/admin_read.rs'],
  ['rustok-payment/src/admin_refund_command.rs', 'rustok-payment/ports/src/admin_refund_command.rs'],
  ['rustok-payment/src/cart_read.rs', 'rustok-payment/ports/src/cart_read.rs'],
  ['rustok-payment/src/order_read.rs', 'rustok-payment/ports/src/order_read.rs'],
  ['rustok-payment/src/ports.rs', 'rustok-payment/ports/src/collection.rs'],
]);

export function readOwnerPortSource(read, file) {
  const prefix = 'crates/modules/';
  const contract = file.startsWith(prefix) && contracts.get(file.slice(prefix.length));
  return contract ? read(prefix + contract) + '\n' + read(file) : read(file);
}
