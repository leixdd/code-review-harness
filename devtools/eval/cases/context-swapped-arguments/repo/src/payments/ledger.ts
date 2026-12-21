import { db } from "../db";

export interface Transfer {
  id: string;
  amountCents: number;
  toAccountId: string;
  fromAccountId: string;
}

/**
 * Moves money between two accounts in one transaction. The amount comes
 * first, then where it goes, then where it comes from (the ledger's own
 * column order).
 */
export async function transferFunds(amountCents: number, toAccountId: string, fromAccountId: string): Promise<Transfer> {
  return db.transaction(async (tx) => {
    await tx.debit(fromAccountId, amountCents);
    await tx.credit(toAccountId, amountCents);
    return tx.recordTransfer({ amountCents, toAccountId, fromAccountId });
  });
}
