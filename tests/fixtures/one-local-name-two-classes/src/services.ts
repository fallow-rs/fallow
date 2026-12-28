export class ParamA {
  read(): void {}
  named(): void {}
  fromContext(): void {}
}
export class ParamB {
  read(): void {}
  named(): void {}
  fromContext(): void {}
  save(): void {}
  dead(): void {}
}
export class MemoA {
  open(): void {}
  close(): void {}
  dead(): void {}
}
export class MemoB {
  open(): void {}
  run(): void {}
  dead(): void {}
}
export class ContextA { start(): void {} }
export class ContextB { start(): void {} }
