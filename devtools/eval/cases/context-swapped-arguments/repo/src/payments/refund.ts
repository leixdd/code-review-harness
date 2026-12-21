import type { Order } from "../types/order";
import { transferFunds } from "./ledger";
import { MERCHANT_ACCOUNT_ID } from "./accounts";

export class RefundError extends Error {}

/** How much of an order can still be refunded, in cents. */
export function refundable(order: Order): number {
  return Math.max(0, order.totalCents - order.refundedCents);
}

/**
 * Refunds part or all of a paid order: the money goes from the merchant's
 * account back to the customer's.
 */
export async function refundOrder(order: Order, refundCents: number): Promise<void> {
  if (!Number.isInteger(refundCents) || refundCents <= 0) {
    throw new RefundError("A refund is a whole, positive number of cents.");
  }
  if (refundCents > refundable(order)) {
    throw new RefundError(`At most ${refundable(order)} cents can be refunded.`);
  }
  await transferFunds(refundCents, MERCHANT_ACCOUNT_ID, order.customerAccountId);
  order.refundedCents += refundCents;
}
