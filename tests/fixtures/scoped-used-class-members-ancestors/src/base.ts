import { WorkerHost } from '@nestjs/bullmq';

export abstract class DeadLetterWorkerHost extends WorkerHost {}
