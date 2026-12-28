// A comment on each of two locations hides the finding.
// fallow-ignore-next-line duplicate-export
export const reset = 1;

// A comment on one of three locations hides that location only.
// fallow-ignore-next-line duplicate-export
export const format = 1;

const left = 1;
const right = 1;
export {
  // fallow-ignore-next-line duplicate-export
  left,
  right,
};

// The other value and the type are then a value and type pair.
// fallow-ignore-next-line duplicate-export
export const Shape = 1;

// No other file exports this name, so the comment hides nothing.
// fallow-ignore-next-line duplicate-export
export const only = 1;

// A default export is never a duplicate, so the comment hides nothing.
// fallow-ignore-next-line duplicate-export
export default 1;
