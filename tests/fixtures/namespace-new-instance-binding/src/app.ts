import * as ns from "./gizmo";

const gizmo = new ns.Gizmo();
gizmo.spin();

export function shadowed(ns: { Gizmo: new () => { rest(): number } }): number {
  const other = new ns.Gizmo();
  return other.rest();
}
