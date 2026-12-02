import { DeadLetterWorkerHost } from './base';
import type { Runner } from './runner';

export class Mixed extends DeadLetterWorkerHost implements Runner {
  run(): void {}
  hydrate(): void {}
}

export class NotMixed extends DeadLetterWorkerHost {
  hydrate(): void {}
}
