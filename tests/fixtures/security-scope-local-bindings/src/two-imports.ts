import * as http from "node:http";
import { STATUS_CODES } from "node:http";

export const codes = STATUS_CODES;

export function viaParameter(http: { get: (url: string) => void }, next: string) {
  return http.get(next);
}

export function viaImport(next: string) {
  return http.get(next);
}
