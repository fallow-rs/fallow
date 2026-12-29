import type {
  GenericRepo,
  OverrideRepo,
  PlainRepo,
  PrivateRepo,
  ReadRepo,
  ThisRepo,
} from "./repos";
import { Root } from "./repos";

export class ReadonlyService {
  constructor(readonly repo: ThisRepo) {}

  run() {
    this.repo.viaThis();
  }
}

export class BaseService {
  store?: unknown;
  items?: unknown;
}

export class OverrideService extends BaseService {
  constructor(
    override store: OverrideRepo,
    override items: OverrideRepo[],
  ) {
    super();
  }

  run() {
    this.store.viaOverride();
    for (const item of this.items) item.viaElement();
  }
}

export class OpenService {
  constructor(readonly repo: ReadRepo) {}
}

export class Holder<T extends Root> {
  constructor(readonly item: T) {}
}

export class GenericHolder extends Holder<GenericRepo> {
  run() {
    this.item.viaGeneric();
  }
}

// A parameter without a modifier declares no property, and a private one is
// not readable from outside the class.
export class PlainService {
  constructor(repo: PlainRepo) {}
}

export class PrivateService {
  constructor(private readonly repo: PrivateRepo) {}
}
