import { cartTotal } from "./cart";
import { checkout } from "./checkout";

export function run(): string {
  return `${checkout(2)} ${cartTotal(3)}`;
}
