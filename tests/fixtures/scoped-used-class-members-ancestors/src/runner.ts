export interface Runner {
  run(): void;
}

export class BaseRunner implements Runner {
  run(): void {}
  start(): void {}
}

export class ChildRunner extends BaseRunner {
  start(): void {}
}

export class GrandchildRunner extends ChildRunner {
  start(): void {}
}
