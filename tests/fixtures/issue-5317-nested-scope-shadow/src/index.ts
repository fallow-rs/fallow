import * as e from "./errors";

export const run = (): unknown => {
  class C {
    static {
      const e = { message: 1 };
      void e;
    }
  }
  e.usedError();
  return C;
};

export const pick = (kind: number): number => {
  switch (kind) {
    case 1:
      const e = 1;
      return e;
  }
  return e.usedCode();
};
