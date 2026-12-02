import { DeadLetterWorkerHost } from './bases';

export class BarrelProcessor extends DeadLetterWorkerHost {
  async process(): Promise<void> {}
  handleRetry(): void {}
}
