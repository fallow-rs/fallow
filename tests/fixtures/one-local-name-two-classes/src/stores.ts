import { defineStore } from "pinia";

export const useAStore = defineStore("a", {
  state: () => ({ a1: 1, a2: 2, a3: 3, a4: 4, deadA: 0 }),
  actions: { loadA(): void {}, loadVar(): void {} },
});
export const useBStore = defineStore("b", {
  state: () => ({ b1: 1, b2: 2, b3: 3, b4: 4, deadB: 0 }),
  actions: { loadB(): void {} },
});
export const useCStore = defineStore("c", { state: () => ({ c1: 1 }) });
export const useDStore = defineStore("d", { state: () => ({ d1: 1 }) });
