import { price } from "./pricing";

export function cartTotal(quantity: number): number {
  return price(quantity);
}
