export const usedThroughBarrel = (): string => "prod";

export const viaBarrel = (): string => "barrel";

export interface TestPayload { id: string }

export type EntryBarrelShape = { via: string };
