export class ThisRepo {
  viaThis() {}
  unused() {}
}

export class OverrideRepo {
  viaOverride() {}
  viaElement() {}
}

export class ReadRepo {
  viaInstance() {}
}

export class Root {}

export class OverriddenBase {
  store?: unknown;
}

export class GenericRepo extends Root {
  viaGeneric() {}
}

export class PlainRepo {
  viaPlain() {}
}

export class PrivateRepo {
  viaPrivate() {}
}

export class DefaultRepo {
  viaDefault() {}
}

export class UnboundedRepo {
  viaUnbounded() {}
}

export class AliasRepo {
  viaAlias() {}
}

export class HiddenRepo {
  viaHidden() {}
}
