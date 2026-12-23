import type { Rule } from "@angular-devkit/schematics";
import { isRoot } from "../util";

export default function (): Rule {
  return (tree) => (isRoot(tree.root.path) ? tree : undefined);
}
