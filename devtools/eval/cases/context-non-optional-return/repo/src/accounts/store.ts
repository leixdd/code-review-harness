import { db } from "../db";
import { Account } from "./account";

export class AccountNotFound extends Error {}

/**
 * The account with this id. It never returns null or undefined: an id
 * that matches no account throws AccountNotFound.
 */
export async function findAccount(id: string): Promise<Account> {
  const row = await db.accounts.get(id);
  if (!row) {
    throw new AccountNotFound(`No account ${id}`);
  }
  return new Account(row);
}
