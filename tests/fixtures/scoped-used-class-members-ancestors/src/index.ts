import { AriProcessor } from './cross-file';
import { BarrelProcessor } from './barrel';
import DefaultProcessor from './default-export';
import { SameFileProcessor } from './same-file';
import { ChildRunner, GrandchildRunner } from './runner';
import { Hooked } from './local-implements';
import { Mixed, NotMixed } from './combined';
import { LoopA, LoopB, Plain } from './unrelated';

export const classes = [
  AriProcessor,
  BarrelProcessor,
  DefaultProcessor,
  SameFileProcessor,
  ChildRunner,
  GrandchildRunner,
  Hooked,
  Mixed,
  NotMixed,
  LoopA,
  LoopB,
  Plain,
];
