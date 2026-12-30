import { UntypedA, UntypedB } from "./services";

const entry = new UntypedA();
entry.ping();
export function localEntry(): void {
  const entry = new UntypedB();
  entry.ping();
}
export function callback(visit: (run: (entry: UntypedB) => void) => void): void {
  visit((entry) => entry.outer());
}
