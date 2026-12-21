import { findAccount } from "../accounts/store";
import { sendEmail } from "../mail/send";

/** The plan names as the welcome email spells them. */
const PLAN_NAMES: Record<string, string> = {
  free: "Free",
  team: "Team",
  enterprise: "Enterprise",
};

/**
 * Sends the welcome email for a new account, once: the account records
 * when it was welcomed.
 */
export async function sendWelcome(accountId: string): Promise<void> {
  const account = await findAccount(accountId);
  if (account.welcomedAt) {
    return;
  }
  const plan = PLAN_NAMES[account.plan] ?? account.plan;
  await sendEmail({
    to: account.ownerEmail,
    subject: `Welcome to your ${plan} plan`,
    text: `Hello ${account.ownerName}, your workspace ${account.name} is ready.`,
  });
  account.welcomedAt = new Date();
  await account.save();
}
