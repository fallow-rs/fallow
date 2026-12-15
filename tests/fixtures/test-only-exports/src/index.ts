import { usedThroughBarrel } from "./barrel";
import { usedInProd, type SharedShape } from "./lib";

export const example: SharedShape = { id: "2" };

export const publicApi = (): string => usedInProd() + usedThroughBarrel();
