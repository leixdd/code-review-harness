/** An order as the shop stores it once it is paid. Every field is required: an unpaid order is a Cart. */
export interface Order {
  number: string;
  customer: Customer;
  paidAt: Date;
  items: OrderItem[];
  currency: string;
  /** In minor units (cents), like every amount here. */
  subtotal: number;
  discount: number;
  shipping: number;
  total: number;
  shippingAddress: Address;
}

export interface Customer {
  id: string;
  name: string;
  email: string;
}

export interface OrderItem {
  sku: string;
  name: string;
  quantity: number;
  unitPrice: number;
}

export interface Address {
  line1: string;
  line2?: string;
  city: string;
  postcode: string;
  country: string;
}
