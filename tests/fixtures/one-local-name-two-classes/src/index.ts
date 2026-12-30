import { storeToRefs } from "pinia";
import { createContext, useContext, useMemo } from "react";
import { getContext } from "svelte";
import { ContextA, ContextB, MemoA, MemoB, ParamA, ParamB, UntypedA, UntypedB } from "./services";
import type { EntryProps } from "./services";
export * from "./outer";
import { useAStore, useBStore, useCStore, useDStore } from "./stores";

export const readA = ({ svc }: { svc: ParamA }): void => svc.read();
export const readB = ({ svc }: { svc: ParamB }): void => {
  const { save } = svc;
  save();
  svc.read();
};

interface PropsA { value: ParamA }
export const namedA = ({ value }: PropsA): void => value.named();
export const namedB = ({ value }: PropsB): void => value.named();
interface PropsB { value: ParamB }

const first = createContext(new ParamA());
const second = createContext(new ParamB());
export function useFirst(): void {
  const service: ParamA = useContext(first);
  service.fromContext();
}
export function useSecond(): void {
  const service: ParamB = useContext(second);
  service.fromContext();
}

export const openA = (): void => {
  const memo = useMemo(() => new MemoA(), []);
  const openB = (): void => {
    const memo = useMemo(() => new MemoB(), []);
    memo.open();
  };
  openB();
  memo.open();
  memo.dead();
};

export function nested(): void {
  const item = useMemo(() => new MemoA(), []);
  function run(): void {
    const item = new MemoB();
    item.run();
  }
  run();
  item.close();
}

export const contextA = (): void => {
  const context = getContext<ContextA>("a");
  context.start();
};
export const contextB = (): void => {
  const context = getContext<ContextB>("b");
  context.start();
};
export const shadow = (getContext: <T>(key: string) => { dead(): void }): void => {
  const unrelated = getContext<MemoB>("other");
  unrelated.dead();
};

export const loadA = (): unknown[] => {
  const store = useAStore();
  store.loadA();
  const { a1 } = storeToRefs(store);
  const { a2 } = store;
  const { a3 } = store.$state;
  return [a1, a2, a3, store.$state.a4];
};
export const loadB = (): unknown[] => {
  const store = useBStore();
  store.loadB();
  const { b1 } = storeToRefs(store);
  const { b2 } = store;
  const { b3 } = store.$state;
  return [b1, b2, b3, store.$state.b4];
};

export function loadHoisted(ready: boolean): void {
  if (ready) {
    var local = useAStore();
  } else return;
  local.loadVar();
}
export function sameName(): void {
  const local = new MemoB();
  local.run();
}

export const keysC = (): string[] => {
  const whole = useCStore();
  return Object.keys(whole.$state);
};
export const keysD = (): string[] => {
  const whole = useDStore();
  return Object.keys(whole.$state);
};

export function localA(): void {
  const entry = new UntypedA();
  entry.ping();
}
export function localB(): void {
  const entry = new UntypedB();
  entry.ping();
}
interface Entries {
  visit(callback: (entry: UntypedB) => void): void;
  find(): { entry: UntypedB };
}
export function untyped(entries: Entries): void {
  entries.visit((entry) => entry.each());
  const { entry } = entries.find();
  entry.pick();
}
export const imported = ({ entry }: EntryProps): void => entry.imported();
export const byDefault = (entry: UntypedB, run = entry.byDefault()): void => run;
