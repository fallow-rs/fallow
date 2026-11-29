export type Mode = "node" | "jsdom";

export const isNode = (mode: Mode): boolean => mode === "node";
