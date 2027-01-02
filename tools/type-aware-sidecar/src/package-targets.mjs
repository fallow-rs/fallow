import { existsSync } from "node:fs";
import path from "node:path";

// The export conditions that the type checker can select. `import` and
// `require` are both in the set, because the caller does not know the module
// kind of the request.
const CHECKER_CONDITIONS = new Set(["types", "import", "require", "node", "default"]);
const LEGACY_EXTENSIONS = ["", ".d.ts", ".ts", ".js", ".cjs", ".mjs", ".json"];

const isTypesCondition = (condition) => condition === "types" || condition.startsWith("types@");

const isRelativeTarget = (target) => typeof target === "string" && target.startsWith("./");

/** Split the reachable targets of an exports entry into declarations and implementations. */
const collectTargets = (entry, customConditions, underTypes, targets) => {
  if (isRelativeTarget(entry)) {
    (underTypes ? targets.declarations : targets.implementations).push(entry);
  } else if (Array.isArray(entry)) {
    for (const item of entry) collectTargets(item, customConditions, underTypes, targets);
  } else if (entry && typeof entry === "object") {
    for (const [condition, value] of Object.entries(entry)) {
      const types = isTypesCondition(condition);
      if (types || CHECKER_CONDITIONS.has(condition) || customConditions.includes(condition)) {
        collectTargets(value, customConditions, underTypes || types, targets);
      }
    }
  }
  return targets;
};

/**
 * Find the exports entry for a subpath (`.` or `./name`). An exact key wins,
 * then the pattern key with the longest prefix. For equal prefixes, the longest
 * suffix wins. `wildcard` is the text that the `*` of a pattern key matches,
 * and `null` for an exact key.
 */
const exportsEntry = (exportsField, subpath) => {
  const isSubpathMap =
    exportsField !== null &&
    typeof exportsField === "object" &&
    !Array.isArray(exportsField) &&
    Object.keys(exportsField).some((key) => key.startsWith("."));
  if (!isSubpathMap) return subpath === "." ? { entry: exportsField, wildcard: null } : null;
  if (Object.hasOwn(exportsField, subpath) && !subpath.includes("*")) {
    return { entry: exportsField[subpath], wildcard: null };
  }
  let best = null;
  for (const [key, entry] of Object.entries(exportsField)) {
    const star = key.indexOf("*");
    if (star < 0) continue;
    const suffix = key.slice(star + 1);
    if (
      subpath.length > star + suffix.length &&
      subpath.startsWith(key.slice(0, star)) &&
      subpath.endsWith(suffix) &&
      (best === null ||
        star > best.star ||
        (star === best.star && suffix.length > best.suffixLength))
    ) {
      const wildcard = subpath.slice(star, subpath.length - suffix.length);
      best = { entry, star, suffixLength: suffix.length, wildcard };
    }
  }
  return best;
};

const classifyExportsSubpath = (packageDir, exportsField, subpath, customConditions, exists) => {
  const match = exportsEntry(exportsField, subpath);
  if (match === null || match.entry === null) return "not-found";
  const { declarations, implementations } = collectTargets(match.entry, customConditions, false, {
    declarations: [],
    implementations: [],
  });
  const targets = declarations.length > 0 ? declarations : implementations;
  const { wildcard } = match;
  if (wildcard === null) {
    return targets.some((target) => !exists(path.resolve(packageDir, target)))
      ? "not-built"
      : "no-declarations";
  }
  const missing = targets.filter(
    (target) =>
      !exists(
        path.resolve(
          packageDir,
          target.replaceAll("*", () => wildcard),
        ),
      ),
  );
  if (missing.length === 0) return "no-declarations";
  // A pattern accepts each name, so one missing file does not prove a missing
  // build. A missing directory in front of the `*` does.
  const hasMissingDirectory = missing.some((target) => {
    const literal = target.split("*", 1)[0];
    return !exists(path.resolve(packageDir, literal.slice(0, literal.lastIndexOf("/") + 1)));
  });
  return hasMissingDirectory ? "not-built" : "not-found";
};

const legacyEntryTarget = ({ types, typings, main }) =>
  [types, typings, main].find((target) => typeof target === "string" && target.length > 0);

const collectAllStringTargets = (entry, out) => {
  if (typeof entry === "string" && entry.length > 0) {
    out.push(entry);
  } else if (Array.isArray(entry)) {
    for (const item of entry) collectAllStringTargets(item, out);
  } else if (entry && typeof entry === "object") {
    for (const value of Object.values(entry)) collectAllStringTargets(value, out);
  }
  return out;
};

/**
 * Resolve the target strings of a `package.json` `imports` field for a `#`
 * subpath import specifier.
 */
export const resolvePackageImportsTargets = (importsField, specifier) => {
  if (
    importsField === null ||
    typeof importsField !== "object" ||
    Array.isArray(importsField) ||
    !specifier.startsWith("#")
  ) {
    return [];
  }
  let match = null;
  if (Object.hasOwn(importsField, specifier) && !specifier.includes("*")) {
    match = { entry: importsField[specifier], wildcard: null };
  } else {
    for (const [key, entry] of Object.entries(importsField)) {
      const star = key.indexOf("*");
      if (star < 0) continue;
      const suffix = key.slice(star + 1);
      if (
        specifier.length >= star + suffix.length &&
        specifier.startsWith(key.slice(0, star)) &&
        specifier.endsWith(suffix) &&
        (match === null ||
          star > match.star ||
          (star === match.star && suffix.length > match.suffixLength))
      ) {
        const wildcard = specifier.slice(star, specifier.length - suffix.length);
        match = { entry, star, suffixLength: suffix.length, wildcard };
      }
    }
  }
  if (match === null || match.entry === null) return [];
  const rawTargets = collectAllStringTargets(match.entry, []);
  return match.wildcard === null
    ? rawTargets
    : rawTargets.map((target) => target.replaceAll("*", () => match.wildcard));
};

const parseVersionTuple = (version) => {
  const match = String(version ?? "").match(/^(\d+)(?:\.(\d+))?(?:\.(\d+))?/u);
  if (!match) return null;
  return [Number(match[1]), Number(match[2] ?? 0), Number(match[3] ?? 0)];
};

const compareTuples = (left, right) => {
  for (let i = 0; i < 3; i += 1) {
    if (left[i] !== right[i]) return left[i] - right[i];
  }
  return 0;
};

const matchesComparator = (version, raw) => {
  const trimmed = raw.trim();
  if (trimmed === "" || trimmed === "*" || trimmed === "x" || trimmed === "X") return true;
  const match = trimmed.match(
    /^(>=|<=|>|<|=|\^|~)?\s*(\d+|[*xX])(?:\.(\d+|[*xX]))?(?:\.(\d+|[*xX]))?/u,
  );
  if (!match) return false;
  const op = match[1] ?? "";
  const isWild = (part) => part === undefined || part === "*" || part === "x" || part === "X";
  if (isWild(match[2])) return true;
  const major = Number(match[2]);
  const hasMinor = !isWild(match[3]);
  const hasPatch = hasMinor && !isWild(match[4]);
  const minor = hasMinor ? Number(match[3]) : 0;
  const patch = hasPatch ? Number(match[4]) : 0;
  const lower = [major, minor, patch];
  const upper = hasPatch
    ? [major, minor, patch]
    : hasMinor
      ? [major, minor, Number.POSITIVE_INFINITY]
      : [major, Number.POSITIVE_INFINITY, Number.POSITIVE_INFINITY];

  switch (op) {
    case ">=":
      return compareTuples(version, lower) >= 0;
    case "<=":
      return compareTuples(version, upper) <= 0;
    case ">":
      return compareTuples(version, upper) > 0;
    case "<":
      return compareTuples(version, lower) < 0;
    case "^": {
      const cap =
        major > 0
          ? [major + 1, 0, 0]
          : hasMinor && minor > 0
            ? [0, minor + 1, 0]
            : [0, 0, patch + 1];
      return compareTuples(version, lower) >= 0 && compareTuples(version, cap) < 0;
    }
    case "~": {
      const cap = hasMinor ? [major, minor + 1, 0] : [major + 1, 0, 0];
      return compareTuples(version, lower) >= 0 && compareTuples(version, cap) < 0;
    }
    default:
      return compareTuples(version, lower) >= 0 && compareTuples(version, upper) <= 0;
  }
};

const matchesTsVersionRange = (range, tsVersion) => {
  const trimmed = String(range ?? "").trim();
  if (trimmed === "" || trimmed === "*") return true;
  const version = parseVersionTuple(tsVersion);
  if (!version) return false;
  return trimmed.split("||").some((clause) => {
    const text = clause.trim();
    const hyphen = text.match(/^(\S+)\s+-\s+(\S+)$/u);
    if (hyphen) {
      return (
        matchesComparator(version, `>=${hyphen[1]}`) && matchesComparator(version, `<=${hyphen[2]}`)
      );
    }
    return text
      .split(/\s+/u)
      .filter(Boolean)
      .every((part) => matchesComparator(version, part));
  });
};

const selectTypesVersionsMapping = (typesVersions, tsVersion) => {
  if (!typesVersions || typeof typesVersions !== "object" || Array.isArray(typesVersions)) {
    return null;
  }
  for (const [range, mapping] of Object.entries(typesVersions)) {
    if (!mapping || typeof mapping !== "object" || Array.isArray(mapping)) continue;
    if (matchesTsVersionRange(range, tsVersion)) return mapping;
  }
  return null;
};

const matchTypesVersionsPattern = (mapping, lookup) => {
  if (Object.hasOwn(mapping, lookup) && !lookup.includes("*") && Array.isArray(mapping[lookup])) {
    return { replacements: mapping[lookup], wildcard: null };
  }
  let best = null;
  for (const [pattern, replacements] of Object.entries(mapping)) {
    if (!Array.isArray(replacements)) continue;
    const star = pattern.indexOf("*");
    if (star < 0) continue;
    const prefix = pattern.slice(0, star);
    const suffix = pattern.slice(star + 1);
    if (
      lookup.length >= prefix.length + suffix.length &&
      lookup.startsWith(prefix) &&
      lookup.endsWith(suffix) &&
      (best === null || star > best.star)
    ) {
      best = {
        replacements,
        star,
        wildcard: lookup.slice(prefix.length, lookup.length - suffix.length),
      };
    }
  }
  return best;
};

const expandTypesVersionsTargets = (packageDir, typesVersions, lookupKeys, tsVersion) => {
  const mapping = selectTypesVersionsMapping(typesVersions, tsVersion);
  if (!mapping) return [];
  const targets = [];
  for (const lookup of lookupKeys) {
    const match = matchTypesVersionsPattern(mapping, lookup);
    if (!match) continue;
    for (const replacement of match.replacements) {
      if (typeof replacement !== "string" || replacement.length === 0) continue;
      const expanded =
        match.wildcard === null ? replacement : replacement.replaceAll("*", () => match.wildcard);
      targets.push(path.resolve(packageDir, expanded));
    }
  }
  return targets;
};

const shouldUsePackageExports = (compilerOptions) => {
  if (typeof compilerOptions?.resolvePackageJsonExports === "boolean") {
    return compilerOptions.resolvePackageJsonExports;
  }
  const mr = compilerOptions?.moduleResolution;
  if (mr === 1 || mr === 2) return false;
  if (typeof mr === "string") {
    const lower = mr.toLowerCase();
    if (lower === "classic" || lower === "node" || lower === "node10") return false;
  }
  return true;
};

/**
 * Resolve the candidate target paths inside `packageDir` for a package
 * `subpath` (`.` or `./name`).
 */
export const resolvePackageSubpathTargets = (packageDir, manifest, subpath, options = {}) => {
  const {
    allowExports = true,
    compilerOptions = null,
    customConditions = compilerOptions?.customConditions ?? [],
    readManifest = null,
    tsVersion = null,
  } = Array.isArray(options) ? { customConditions: options } : options;

  if (
    allowExports &&
    shouldUsePackageExports(compilerOptions) &&
    manifest &&
    typeof manifest === "object" &&
    manifest.exports !== undefined &&
    manifest.exports !== null
  ) {
    const match = exportsEntry(manifest.exports, subpath);
    if (match === null || match.entry === null) return [];
    const { declarations, implementations } = collectTargets(match.entry, customConditions, false, {
      declarations: [],
      implementations: [],
    });
    const targets = [...declarations, ...implementations];
    return targets.map((target) => {
      const expanded =
        match.wildcard === null ? target : target.replaceAll("*", () => match.wildcard);
      return path.resolve(packageDir, expanded);
    });
  }
  if (subpath !== ".") {
    const direct = path.resolve(packageDir, subpath);
    const candidates = [direct];
    const lookupKey = subpath.startsWith("./") ? subpath.slice(2) : subpath;
    if (manifest && typeof manifest === "object") {
      candidates.push(
        ...expandTypesVersionsTargets(packageDir, manifest.typesVersions, [lookupKey], tsVersion),
      );
    }
    if (readManifest) {
      const nestedManifest = readManifest(path.join(direct, "package.json"));
      if (nestedManifest && typeof nestedManifest === "object") {
        candidates.push(
          ...resolvePackageSubpathTargets(direct, nestedManifest, ".", {
            allowExports: false,
            compilerOptions,
            customConditions,
            readManifest,
            tsVersion,
          }),
        );
      }
    }
    return candidates;
  }
  const candidates = [];
  const lookupKeys = new Set([".", "index", "index.d.ts"]);
  if (manifest && typeof manifest === "object") {
    for (const field of [manifest.types, manifest.typings, manifest.main]) {
      if (typeof field === "string" && field.length > 0) {
        candidates.push(path.resolve(packageDir, field));
        lookupKeys.add(field.replace(/^\.\//u, ""));
      }
    }
    candidates.push(
      ...expandTypesVersionsTargets(packageDir, manifest.typesVersions, [...lookupKeys], tsVersion),
    );
  }
  candidates.push(path.resolve(packageDir, "index"));
  return candidates;
};

/**
 * Classify a request that does not resolve to an installed package.
 * `subpath` is `.` for the package itself, and `./name` for a subpath. A target
 * for which `isReadable` is false counts as a missing file.
 */
export const classifyInstalledPackage = (
  packageDir,
  manifest,
  subpath,
  { customConditions = [], isReadable },
) => {
  if (manifest === null || typeof manifest !== "object") return "no-declarations";
  const exists = (file) => isReadable(file) && existsSync(file);
  if (manifest.exports !== undefined && manifest.exports !== null) {
    return classifyExportsSubpath(packageDir, manifest.exports, subpath, customConditions, exists);
  }
  const target = legacyEntryTarget(manifest);
  const isMissing =
    target !== undefined &&
    LEGACY_EXTENSIONS.every(
      (extension) => !exists(path.resolve(packageDir, `${target}${extension}`)),
    );
  return isMissing ? "not-built" : "no-declarations";
};
