export interface Register {}

export interface UnusedOptions {}

export type RegisteredRouter = Register extends { router: infer R } ? R : unknown;

export function getRouter(): RegisteredRouter {
  return undefined as never;
}
