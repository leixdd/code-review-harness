/** An amount in minor units (cents) as text in its currency: formatMoney(1250, "EUR") is "€12.50". */
export function formatMoney(amountMinor: number, currency: string): string {
  return new Intl.NumberFormat("en-GB", { style: "currency", currency }).format(amountMinor / 100);
}
