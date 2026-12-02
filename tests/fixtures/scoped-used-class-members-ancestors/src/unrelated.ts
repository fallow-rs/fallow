export class Plain {
  process(): void {}
  start(): void {}
}

export class LoopA extends LoopB {
  process(): void {}
}

export class LoopB extends LoopA {
  process(): void {}
}
