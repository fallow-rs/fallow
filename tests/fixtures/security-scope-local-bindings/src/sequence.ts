import { redirect as go } from "react-router";

type Redirect = (target: string) => Response;

export function viaSequence(go: Redirect, next: string) {
  return (0, go)(next);
}

export function viaImport(next: string) {
  return (0, go)(next);
}
