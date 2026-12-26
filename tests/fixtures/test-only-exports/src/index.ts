import { usedThroughBarrel } from "./barrel";
import { usedInProd, type SharedShape } from "./lib";

export { EntryPublicGreeter, type EntryPublicShape } from "./lib";
export type { EntryBarrelShape } from "./barrel";

export const example: SharedShape = { id: "2" };

export const publicApi = (): string => usedInProd() + usedThroughBarrel();
