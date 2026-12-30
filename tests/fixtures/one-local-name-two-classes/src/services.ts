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
export class UntypedA { ping(): void {} }
export class UntypedB {
  ping(): void {}
  each(): void {}
  pick(): void {}
  outer(): void {}
  imported(): void {}
  byDefault(): void {}
  dead(): void {}
}
export interface EntryProps { entry: UntypedB }
export class ContextA { start(): void {} }
export class ContextB { start(): void {} }
