import { DeadLetterWorkerHost } from './base';

export default class extends DeadLetterWorkerHost {
  async process(): Promise<void> {}
}
