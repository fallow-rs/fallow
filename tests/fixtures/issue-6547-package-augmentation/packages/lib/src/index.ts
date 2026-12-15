export interface Register {}

export interface UnusedOptions {}

export const Store = 1;

export namespace Plugins {
  export interface Options {}
  export interface Unused {}
}

type RegisteredRouter = Register extends { router: infer R } ? R : unknown;

export function getRouter(): RegisteredRouter {
  return undefined as never;
}
