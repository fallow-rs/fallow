import fallback, { Shape, format, left, only, reset, right } from "./a";
import {
  Shape as ShapeB,
  format as formatB,
  left as leftB,
  reset as resetB,
  right as rightB,
  Size,
} from "./b";
import { format as formatC, type Shape as ShapeC, type Size as SizeC } from "./c";
import { reset as forwarded } from "./barrel";

const shapes: ShapeC[] = [Shape, ShapeB];
const size: SizeC = Size;
console.log(size);
console.log(fallback, shapes, format, formatB, formatC, only, forwarded);
console.log(reset, resetB, left, leftB, right, rightB);
