'use client';

export const load = async (): Promise<string | undefined> => {
  const module = await import('./dynamic-reader');
  return module.readDynamic();
};
