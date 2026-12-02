import { OnModuleInit } from '@nestjs/common';

export class DirectService implements OnModuleInit {
  onModuleInit(): void {}
}

export abstract class InitBase implements OnModuleInit {
  abstract onModuleInit(): void;
}

export class ChildService extends InitBase {
  onModuleInit(): void {}
}
