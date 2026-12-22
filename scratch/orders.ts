import { db } from "./db";

export async function findOrders(customer: string) {
  return db.query("SELECT * FROM orders WHERE customer = $1", [customer]);
}
