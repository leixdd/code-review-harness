import type { Order } from "../types/order";
import { formatMoney } from "../lib/money";

/** The plain-text receipt emailed once an order is paid. */
export function receiptText(order: Order): string {
  const lines: string[] = [];
  lines.push(`Hello ${order.customer.name},`);
  lines.push("");
  lines.push(`Thank you for order ${order.number}, paid on ${order.paidAt.toISOString().slice(0, 10)}.`);
  lines.push("");
  for (const item of order.items) {
    lines.push(`  ${item.quantity} x ${item.name}  ${formatMoney(item.unitPrice * item.quantity, order.currency)}`);
  }
  lines.push("");
  lines.push(`Subtotal  ${formatMoney(order.subtotal, order.currency)}`);
  if (order.discount > 0) {
    lines.push(`Discount  -${formatMoney(order.discount, order.currency)}`);
  }
  lines.push(`Shipping  ${formatMoney(order.shipping, order.currency)}`);
  lines.push(`Total     ${formatMoney(order.total, order.currency)}`);
  lines.push("");
  const a = order.shippingAddress;
  lines.push(`Shipping to ${a.line1}, ${a.city} ${a.postcode}`);
  return lines.join("\n");
}

export function receiptSubject(order: Order): string {
  return `Your receipt for order ${order.number}`;
}
