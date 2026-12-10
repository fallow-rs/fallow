import type { NavigateOptions as redirect } from "react-router";

declare function redirect(value: string): number;

export function viaAmbient(value: string) {
  return redirect(value);
}
