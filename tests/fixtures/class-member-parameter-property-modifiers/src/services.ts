import type {
  AliasRepo,
  GenericRepo,
  OverrideRepo,
  PlainRepo,
  PrivateRepo,
  ReadRepo,
  ThisRepo,
  UnboundedRepo,
} from "./repos";
import { DefaultRepo, HiddenRepo, Root } from "./repos";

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

export class DefaultService {
  constructor(readonly repo = new DefaultRepo()) {}

  run() {
    this.repo.viaDefault();
  }
}

class OtherRepo {
  viaHidden() {}
}

// The parameter `HiddenRepo` hides the imported class in the default value.
export class HiddenService {
  constructor(
    HiddenRepo = OtherRepo,
    readonly repo = new HiddenRepo(),
  ) {}

  run() {
    this.repo.viaHidden();
  }
}

export const imported = HiddenRepo;

export class UnboundedHolder<T> {
  constructor(readonly item: T) {}
}

export class UnboundedService extends UnboundedHolder<UnboundedRepo> {
  run() {
    this.item.viaUnbounded();
  }
}

class AliasBase {
  repo?: AliasRepo;
}

// The analysis does not resolve this alias. The binding of the base property
// gives the credit.
type LocalAlias = AliasRepo;

export class AliasService extends AliasBase {
  constructor(override repo: LocalAlias) {
    super();
  }

  run() {
    this.repo.viaAlias();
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
