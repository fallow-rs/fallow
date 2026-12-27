import * as errors from "./classes";
import {
  AfterWhile, And, Base, Destructured, Early, Else, ElseExit, Field, First, Loop,
  Or, Outside, Path, Second, Sub, Ternary, UnionA, UnionB, While, Whole,
} from "./classes";

export function check(value: unknown): void {
  if (value instanceof First) value.first();
  else if (value instanceof Second) value.second();
  else if (value instanceof Destructured) {
    const { m } = value;
    m();
  } else if (value instanceof Whole) {
    Object.keys(value);
  }
}

export const ternary = (v: unknown): void => v instanceof Ternary ? v.m() : undefined;
export const and = (v: unknown): void => { v instanceof And && v.m(); };
export const or = (v: unknown): void => { !(v instanceof Or) || v.m(); };

export function loop(v: unknown): void {
  while (v instanceof While) {
    v.m();
    v = null;
  }
}
export function parent(v: AfterWhile | { up: AfterWhile }): void {
  while (!(v instanceof AfterWhile)) v = v.up;
  v.m();
}
export function early(v: unknown): void {
  if (!(v instanceof Early)) {
    console.error(v);
    throw v;
  }
  v.m();
}
export function skip(list: unknown[]): void {
  for (const item of list) {
    if (!(item instanceof Loop)) continue;
    item.m();
  }
}
export function other(v: unknown): void {
  if (!(v instanceof Else)) console.error(v);
  else v.m();
}
export function exit(v: unknown): void {
  if (v instanceof ElseExit) console.log("ready");
  else return;
  v.m();
}
export function union(v: unknown): void {
  if (v instanceof UnionA || v instanceof UnionB) v.m();
}
export class Holder {
  x: unknown;
  run(): void {
    if (this.x instanceof Field) this.x.m();
  }
}
new Holder().run();

export function path(event: { detail: unknown }): void {
  if (event.detail instanceof Path) event.detail.m();
}
export function namespaced(v: unknown): void {
  if (v instanceof errors.Namespaced) v.m();
}
export function typed(value: Base): void {
  if (value instanceof Sub) {
    value.sub();
    value.inside();
  }
  value.behind();
}
export function outside(obj: { m(): void }): void {
  {
    if (!(obj instanceof Outside)) return;
  }
  obj.m();
}
