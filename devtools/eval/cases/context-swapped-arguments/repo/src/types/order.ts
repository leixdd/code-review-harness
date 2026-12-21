export interface Order {
  id: string;
  customerAccountId: string;
  totalCents: number;
  refundedCents: number;
}
