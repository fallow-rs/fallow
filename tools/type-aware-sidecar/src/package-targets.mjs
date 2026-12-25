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

const classifyExportsSubpath = (packageDir, exportsField, subpath, customConditions) => {
  const match = exportsEntry(exportsField, subpath);
  if (match === null || match.entry === null) return "not-found";
  const { declarations, implementations } = collectTargets(match.entry, customConditions, false, {
    declarations: [],
    implementations: [],
  });
  const targets = declarations.length > 0 ? declarations : implementations;
  const { wildcard } = match;
  if (wildcard === null) {
    return targets.some((target) => !existsSync(path.resolve(packageDir, target)))
      ? "not-built"
      : "no-declarations";
  }
  const missing = targets.filter(
    (target) =>
      !existsSync(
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
    return !existsSync(path.resolve(packageDir, literal.slice(0, literal.lastIndexOf("/") + 1)));
  });
  return hasMissingDirectory ? "not-built" : "not-found";
};

const legacyEntryTarget = ({ types, typings, main }) =>
  [types, typings, main].find((target) => typeof target === "string" && target.length > 0);

/**
 * Classify a request that does not resolve to an installed package.
 * `subpath` is `.` for the package itself, and `./name` for a subpath.
 */
export const classifyInstalledPackage = (packageDir, manifest, subpath, customConditions = []) => {
  if (manifest === null || typeof manifest !== "object") return "no-declarations";
  if (manifest.exports !== undefined && manifest.exports !== null) {
    return classifyExportsSubpath(packageDir, manifest.exports, subpath, customConditions);
  }
  const target = legacyEntryTarget(manifest);
  const isMissing =
    target !== undefined &&
    LEGACY_EXTENSIONS.every(
      (extension) => !existsSync(path.resolve(packageDir, `${target}${extension}`)),
    );
  return isMissing ? "not-built" : "no-declarations";
};
