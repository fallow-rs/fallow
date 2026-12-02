import { DeadLetterWorkerHost } from './base';

abstract class RetryingWorkerHost extends DeadLetterWorkerHost {}

export class AriProcessor extends RetryingWorkerHost {
  async process(): Promise<void> {}
  unusedHelper(): void {}
}
