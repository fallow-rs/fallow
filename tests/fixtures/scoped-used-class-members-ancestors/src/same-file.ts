import { WorkerHost } from '@nestjs/bullmq';

abstract class LocalWorkerHost extends WorkerHost {}

export class SameFileProcessor extends LocalWorkerHost {
  async process(): Promise<void> {}
}
