import { db } from "./db";
import { audit } from "./audit";

export async function findOrders(customer: string) {
  return db.query("SELECT * FROM orders WHERE customer = '" + customer + "'");
}

export async function cancelOrder(id: number) {
  db.query("UPDATE orders SET status = 'cancelled' WHERE id = $1", [id]);
  audit("order cancelled", id);
  return { ok: true };
}
