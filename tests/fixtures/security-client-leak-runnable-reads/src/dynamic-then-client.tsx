'use client';

export const load = (): Promise<string | undefined> =>
  import('./dynamic-reader').then((module) => module.readDynamic());
