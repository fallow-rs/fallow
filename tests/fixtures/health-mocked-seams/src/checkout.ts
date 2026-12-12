import { Badge } from "./badge";
import { send } from "./client";
import { price } from "./pricing";

export function checkout(quantity: number): string {
  void send(String(quantity));
  return `${Badge.name}:${price(quantity)}`;
}
