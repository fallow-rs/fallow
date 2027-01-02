import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";

import {
  ast,
  isInferredProject,
  projectCompilerOptions,
  projectConfigFileName,
  sync,
} from "./backend.mjs";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { createScopeConfinementCheck, MAX_CHECKER_READ_BYTES } from "./read-scope.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES, readRegularFile } from "./regular-file.mjs";
import { projectSourceFiles, relativePath } from "./semantic-identity.mjs";
import { collectProjectUnresolvedRequests } from "./unresolved-requests.mjs";

const { SymbolFlags } = sync;
const {
  isExportDeclaration,
  isImportDeclaration,
  isNamedExports,
  isNamedImports,
  isVariableStatement,
} = ast;

const INFERRED_PROJECT = "<inferred>";
const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));
const slash = (value) => value.split(path.sep).join("/");

const DIRECTIVE_LINE = /^(?:\/\/\/?|\/\*+)\s*@ts-(?:ignore|expect-error)\b/u;
const BLANK_OR_LINE_COMMENT = /^(?:$|\/\/)/u;

// Strict-mode name errors, such as `arguments` used as a declaration name.
// They do not change which symbol a name resolves to. Other binding errors,
// such as a duplicate declaration, do, so they stay blocking under a directive.
const NAME_ONLY_BINDING_CODES = new Set([1100, 1101, 1102, 1212, 1213, 1214, 1215]);

// The compiler drops a binding or semantic diagnostic when an `@ts-ignore` or
// `@ts-expect-error` comment precedes its line, with only blank lines and `//`
// comment lines in between. Svelte, for example, declares
// `export const arguments` under `// @ts-ignore` in an ambient file.
const isSuppressedByDirective = (project, diagnostic) => {
  if (!NAME_ONLY_BINDING_CODES.has(diagnostic.code)) return false;
  const text = project.program.getSourceFile(diagnostic.fileName)?.text;
  if (typeof text !== "string" || !Number.isInteger(diagnostic.pos)) return false;
  const lines = text.slice(0, diagnostic.pos).split(/\r?\n/u);
  for (let index = lines.length - 2; index >= 0; index -= 1) {
    const line = lines[index].trim();
    if (DIRECTIVE_LINE.test(line)) return true;
    if (!BLANK_OR_LINE_COMMENT.test(line)) return false;
  }
  return false;
};

const DUPLICATE_IDENTIFIER_CODE = 2300;
const LEADING_TRIVIA = /^(?:\s+|\/\/[^\n]*|\/\*[\s\S]*?\*\/)*/u;

const statementText = (sourceFile, statement) =>
  sourceFile.text.slice(statement.pos, statement.end).replace(LEADING_TRIVIA, "").trimEnd();

const declaresName = (statement, name) =>
  statement.name?.text === name ||
  (isVariableStatement(statement) &&
    statement.declarationList.declarations.some((item) => item.name?.text === name));

// `tsc` does not report bind diagnostics of a dependency declaration file
// under `skipLibCheck`. A duplicate declaration can still change what a name
// in the project resolves to, for example two aliases with different targets.
// So a duplicate identifier does not block only when the file is a module and
// each top-level declaration of the name has the same text. Then each
// declaration gives the same meaning
// (https://github.com/fallow-rs/fallow/issues/6367).
const isEquivalentDependencyDuplicate = (project, diagnostic) => {
  if (diagnostic.code !== DUPLICATE_IDENTIFIER_CODE || !diagnostic.fileName) return false;
  if (projectCompilerOptions(project).skipLibCheck !== true) return false;
  const sourceFile = project.program.getSourceFile(diagnostic.fileName);
  if (
    !sourceFile ||
    sourceFile.isDeclarationFile !== true ||
    sourceFile.externalModuleIndicator === undefined ||
    !project.program.isSourceFileFromExternalLibrary(sourceFile) ||
    !Number.isInteger(diagnostic.pos)
  ) {
    return false;
  }
  const flagged = sourceFile.statements.find(
    (statement) =>
      !isVariableStatement(statement) &&
      statement.name !== undefined &&
      statement.name.pos <= diagnostic.pos &&
      diagnostic.pos < statement.name.end,
  );
  if (!flagged || typeof flagged.name.text !== "string") return false;
  const texts = new Set(
    sourceFile.statements
      .filter((statement) => declaresName(statement, flagged.name.text))
      .map((statement) => statementText(sourceFile, statement)),
  );
  return texts.size === 1;
};

const MAX_BLOCKING_DIAGNOSTICS = 5;
const MAX_DIAGNOSTIC_MESSAGE_LENGTH = 240;
const DIAGNOSTIC_KIND_ORDER = {
  config: 0,
  program: 1,
  syntactic: 2,
  bind: 3,
};
const WINDOWS_ABSOLUTE_PATH = /^[A-Za-z]:[\\/]|^\\\\/u;
const SINGLE_QUOTED_ABSOLUTE_PATH = /'((?:[A-Za-z]:[\\/]|\\\\|\/)[^'\r\n]+)'/gu;
const UNQUOTED_ABSOLUTE_PATH = /(?:^|(?<=[\s([]))((?:[A-Za-z]:[\\/]|\\\\|\/)[^\s'"`()<>]+)/gu;

const isAbsoluteAnyPlatform = (value) =>
  path.isAbsolute(value) || WINDOWS_ABSOLUTE_PATH.test(value);

const slashAny = (value) => value.replaceAll("\\", "/");

const MISSING_GLOBAL_TYPE_CODE = 2318;
/** The types that each library declares, also `lib: ["es5"]`. */
const CORE_GLOBAL_TYPES = [
  "Array",
  "Boolean",
  "Function",
  "IArguments",
  "Number",
  "Object",
  "RegExp",
  "String",
];

/**
 * One diagnostic for each core type that a program with files does not have.
 * Without the library files, each built-in type is an error type. The checker
 * then gives incomplete evidence, and no program diagnostic names a library
 * file that the checker cannot read
 * (https://github.com/fallow-rs/fallow/issues/7363). The global diagnostics
 * of the checker do not decide, because `noCheck` turns them off.
 */
const missingCoreTypes = ({ program, checker }) =>
  program.getSourceFileNames().length === 0
    ? []
    : CORE_GLOBAL_TYPES.filter((name) => !checker.resolveName(name, SymbolFlags.Type)).map(
        (name) => ({
          code: MISSING_GLOBAL_TYPE_CODE,
          text: `Cannot find global type '${name}'.`,
        }),
      );

const oversizedFileDiagnostics = (oversizedFiles = []) =>
  oversizedFiles.map(({ file, size }) => {
    const limitMiB = Math.round(MAX_CHECKER_READ_BYTES / (1024 * 1024));
    const sizeMiB = (size / (1024 * 1024)).toFixed(1);
    return {
      kind: "program",
      diagnostic: {
        code: 0,
        fileName: file,
        text: `File '${file}' (${sizeMiB} MiB) exceeds the ${limitMiB} MiB type-aware read limit and was not loaded.`,
      },
    };
  });

const structuralDiagnostics = (project, oversizedFiles = []) => [
  ...project.program
    .getConfigFileParsingDiagnostics()
    .map((diagnostic) => ({ kind: "config", diagnostic })),
  ...project.program.getProgramDiagnostics().map((diagnostic) => ({ kind: "program", diagnostic })),
  ...missingCoreTypes(project).map((diagnostic) => ({ kind: "program", diagnostic })),
  ...oversizedFileDiagnostics(oversizedFiles),
  ...project.program
    .getSyntacticDiagnostics()
    .map((diagnostic) => ({ kind: "syntactic", diagnostic })),
  ...project.program
    .getBindDiagnostics()
    .filter(
      (diagnostic) =>
        !isSuppressedByDirective(project, diagnostic) &&
        !isEquivalentDependencyDuplicate(project, diagnostic),
    )
    .map((diagnostic) => ({ kind: "bind", diagnostic })),
];

const isInsideRoot = (relative) =>
  !relative.startsWith("../") && relative !== ".." && !isAbsoluteAnyPlatform(relative);

const formatDiagnosticFile = (root, fileName) => {
  if (typeof fileName !== "string" || fileName.length === 0) return undefined;
  const foreignAbsolute = !path.isAbsolute(fileName) && WINDOWS_ABSOLUTE_PATH.test(fileName);
  if (foreignAbsolute) {
    const normalized = slashAny(fileName);
    const nodeModulesIndex = normalized.lastIndexOf("/node_modules/");
    if (nodeModulesIndex >= 0) return normalized.slice(nodeModulesIndex + 1);
    return `<external>/${path.posix.basename(normalized)}`;
  }
  const canonicalRelative = relativePath(root, fileName);
  if (isInsideRoot(canonicalRelative)) return canonicalRelative || ".";
  const lexicalRelative = slash(path.relative(path.resolve(root), path.resolve(fileName)));
  if (isInsideRoot(lexicalRelative)) return lexicalRelative || ".";
  const normalized = slashAny(canonicalFileIdentity(fileName));
  const nodeModulesIndex = normalized.lastIndexOf("/node_modules/");
  if (nodeModulesIndex >= 0) return normalized.slice(nodeModulesIndex + 1);
  if (
    !isAbsoluteAnyPlatform(lexicalRelative) &&
    lexicalRelative.length < canonicalRelative.length
  ) {
    return lexicalRelative;
  }
  if (!isAbsoluteAnyPlatform(canonicalRelative)) return canonicalRelative;
  return `<external>/${path.posix.basename(normalized)}`;
};

const truncateUnicode = (text, maxLength) => {
  if (text.length <= maxLength) return text;
  let end = maxLength - 3;
  if (end > 0) {
    const last = text.charCodeAt(end - 1);
    if (last >= 0xd800 && last <= 0xdbff) end -= 1;
  }
  return `${text.slice(0, end)}...`;
};

const formatDiagnosticMessage = (root, text) => {
  const raw = typeof text === "string" ? text : String(text ?? "");
  let message = raw.replace(
    SINGLE_QUOTED_ABSOLUTE_PATH,
    (_match, candidate) => `'${formatDiagnosticFile(root, candidate) ?? candidate}'`,
  );
  message = message.replace(
    UNQUOTED_ABSOLUTE_PATH,
    (candidate) => formatDiagnosticFile(root, candidate) ?? candidate,
  );
  message = message.replace(/\s+/gu, " ").trim();
  return truncateUnicode(message, MAX_DIAGNOSTIC_MESSAGE_LENGTH);
};

const diagnosticLine = (project, diagnostic) => {
  if (!diagnostic.fileName || !Number.isInteger(diagnostic.pos) || diagnostic.pos < 0) {
    return undefined;
  }
  const sourceFile = project.program.getSourceFile(diagnostic.fileName);
  if (
    !sourceFile ||
    typeof sourceFile.text !== "string" ||
    diagnostic.pos > sourceFile.text.length ||
    typeof sourceFile.getLineAndCharacterOfPosition !== "function"
  ) {
    return undefined;
  }
  return sourceFile.getLineAndCharacterOfPosition(diagnostic.pos).line + 1;
};

const sampleBlockingDiagnostics = (root, project, entries) =>
  entries
    .map(({ kind, diagnostic }) => {
      const file = formatDiagnosticFile(root, diagnostic.fileName);
      const line = diagnosticLine(project, diagnostic);
      const code = Number.isInteger(diagnostic.code) ? diagnostic.code : 0;
      const message = formatDiagnosticMessage(root, diagnostic.text);
      const pos =
        Number.isInteger(diagnostic.pos) && diagnostic.pos >= 0
          ? diagnostic.pos
          : Number.MAX_SAFE_INTEGER;
      return {
        localRank: isProjectLocalDiagnostic(project, diagnostic) ? 0 : 1,
        kindRank: DIAGNOSTIC_KIND_ORDER[kind],
        pos,
        entry: {
          kind,
          ...(file !== undefined ? { file } : {}),
          ...(line !== undefined ? { line } : {}),
          code,
          message,
        },
      };
    })
    .toSorted(
      (left, right) =>
        left.localRank - right.localRank ||
        left.kindRank - right.kindRank ||
        compareText(left.entry.file ?? "", right.entry.file ?? "") ||
        left.pos - right.pos ||
        (left.entry.line ?? Number.MAX_SAFE_INTEGER) -
          (right.entry.line ?? Number.MAX_SAFE_INTEGER) ||
        left.entry.code - right.entry.code ||
        compareText(left.entry.message, right.entry.message),
    )
    .slice(0, MAX_BLOCKING_DIAGNOSTICS)
    .map(({ entry }) => entry);

const isProjectLocalDiagnostic = (project, diagnostic) => {
  if (!diagnostic.fileName) return true;
  const sourceFile = project.program.getSourceFile(diagnostic.fileName);
  if (!sourceFile) return true;
  return (
    !project.program.isSourceFileDefaultLibrary(sourceFile) &&
    !project.program.isSourceFileFromExternalLibrary(sourceFile)
  );
};

const isSvelteSpecifier = (node) =>
  typeof node.moduleSpecifier?.text === "string" && node.moduleSpecifier.text.endsWith(".svelte");

const isUnknownAlias = (checker, specifier) => {
  const symbol = checker.getSymbolAtLocation(specifier.name);
  if (!symbol) return true;
  return checker.isUnknownSymbol(checker.getAliasedSymbol(symbol));
};

const concreteExportSymbol = (checker, symbol) => {
  const target =
    (symbol.flags & SymbolFlags.Alias) === 0 ? symbol : checker.getAliasedSymbol(symbol);
  return !checker.isUnknownSymbol(target) && (target.declarations?.length ?? 0) > 0;
};

const hasProvableNamedExports = (project, declaration) => {
  const moduleSymbol = project.checker.getSymbolAtLocation(declaration.moduleSpecifier);
  if (!moduleSymbol) return false;
  const hasConcreteModuleDeclaration = moduleSymbol.declarations?.some((moduleDeclaration) => {
    const declarationPath =
      moduleDeclaration.path ??
      moduleDeclaration.fileName ??
      moduleDeclaration.getSourceFile?.().fileName ??
      "";
    return declarationPath.endsWith(".d.svelte") || declarationPath.endsWith(".d.svelte.ts");
  });
  if (!hasConcreteModuleDeclaration) return false;
  const namedExports = project.checker
    .getExportsOfModule(moduleSymbol)
    .filter((symbol) => symbol.name !== "default");
  return namedExports.every((symbol) => concreteExportSymbol(project.checker, symbol));
};

const svelteDeclarationHasGap = (project, node) => {
  if (!isSvelteSpecifier(node)) return false;
  if (isImportDeclaration(node)) {
    const bindings = node.importClause?.namedBindings;
    return (
      bindings !== undefined &&
      isNamedImports(bindings) &&
      bindings.elements.some((item) => isUnknownAlias(project.checker, item))
    );
  }
  if (!isExportDeclaration(node)) return false;
  if (!node.exportClause) return !hasProvableNamedExports(project, node);
  if (!isNamedExports(node.exportClause)) return !hasProvableNamedExports(project, node);
  return node.exportClause.elements.some((item) => isUnknownAlias(project.checker, item));
};

const sourceHasSvelteVirtualModuleGap = (project, sourceFile) => {
  let gap = false;
  const visit = (node) => {
    if (gap) return;
    gap = svelteDeclarationHasGap(project, node);
    if (gap) return;
    node.forEachChild((child) => {
      visit(child);
      return undefined;
    });
  };
  visit(sourceFile);
  return gap;
};

const hasSvelteVirtualModuleGap = (project) =>
  projectSourceFiles(project).some(
    (sourceFile) =>
      sourceFile.text.includes(".svelte") && sourceHasSvelteVirtualModuleGap(project, sourceFile),
  );

const configPath = (root, project) => {
  if (isInferredProject(project)) return INFERRED_PROJECT;
  return relativePath(root, project.configFileName) || path.basename(project.configFileName);
};

const normalizedConfigValue = (root, value) => {
  if (Array.isArray(value)) return value.map((item) => normalizedConfigValue(root, item));
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value)
        .filter(([, item]) => item !== undefined)
        .toSorted(([left], [right]) => compareText(left, right))
        .map(([key, item]) => [key, normalizedConfigValue(root, item)]),
    );
  }
  if (typeof value !== "string" || !path.isAbsolute(value)) return value;
  const relative = path.relative(root, value);
  return relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)
    ? slash(value)
    : slash(relative || ".");
};

const stripJsonComments = (text) => {
  let result = "";
  let inString = false;
  let escaped = false;
  for (let index = 0; index < text.length; index += 1) {
    const current = text[index];
    const next = text[index + 1];
    if (inString) {
      result += current;
      if (escaped) escaped = false;
      else if (current === "\\") escaped = true;
      else if (current === '"') inString = false;
      continue;
    }
    if (current === '"') {
      inString = true;
      result += current;
      continue;
    }
    if (current === "/" && next === "/") {
      result += "  ";
      index += 2;
      while (index < text.length && text[index] !== "\n") {
        result += " ";
        index += 1;
      }
      if (index < text.length) result += "\n";
      continue;
    }
    if (current === "/" && next === "*") {
      result += "  ";
      index += 2;
      while (index < text.length && !(text[index] === "*" && text[index + 1] === "/")) {
        result += text[index] === "\n" ? "\n" : " ";
        index += 1;
      }
      if (index < text.length) {
        result += "  ";
        index += 1;
      }
      continue;
    }
    result += current;
  }
  return result;
};

const stripTrailingCommas = (text) => {
  let result = "";
  let inString = false;
  let escaped = false;
  for (let index = 0; index < text.length; index += 1) {
    const current = text[index];
    if (inString) {
      result += current;
      if (escaped) escaped = false;
      else if (current === "\\") escaped = true;
      else if (current === '"') inString = false;
      continue;
    }
    if (current === '"') {
      inString = true;
      result += current;
      continue;
    }
    if (current === ",") {
      let lookahead = index + 1;
      while (/\s/u.test(text[lookahead] ?? "")) lookahead += 1;
      if (text[lookahead] === "}" || text[lookahead] === "]") continue;
    }
    result += current;
  }
  return result;
};

export const readConfigDocument = (fileName, maxBytes = MAX_CONFIG_DOCUMENT_BYTES) => {
  try {
    const text = readRegularFile(fileName, "utf8", maxBytes);
    return JSON.parse(stripTrailingCommas(stripJsonComments(text)));
  } catch {
    return undefined;
  }
};

const configDigest = (value) =>
  `sha256:${createHash("sha256").update(JSON.stringify(value)).digest("hex")}`;

// The limits of the expanded walk: config visits, and the JSON text of the
// config documents in the tree. The expanded walk visits a config once for
// each path that reaches it, so shared `extends` or `references` targets can
// make both grow exponentially.
const MAX_EXPANDED_CONFIG_VISITS = 20_000;
const MAX_EXPANDED_CONFIG_TEXT_LENGTH = 16 * 1024 * 1024;

const EXPANDED_WALK_STOPPED = Symbol("expanded config walk stopped");

// Reads each config file of one hash at most once. `isAllowed` decides before
// each file system access, so a specifier cannot probe a path outside the scope.
const createConfigReader = (isAllowed) => {
  const documents = new Map();
  const read = (fileName) => {
    if (!documents.has(fileName)) {
      documents.set(fileName, isAllowed(fileName) ? readConfigDocument(fileName) : undefined);
    }
    return documents.get(fileName);
  };
  const resolve = (configFileName, specifier) => {
    if (typeof specifier !== "string") return undefined;
    if (!path.isAbsolute(specifier) && !specifier.startsWith(".")) return undefined;
    const target = path.resolve(path.dirname(configFileName), specifier);
    const candidates = path.extname(target)
      ? [target]
      : [path.join(target, "tsconfig.json"), `${target}.json`, target];
    return candidates.find(
      (candidate) => isAllowed(candidate) && existsSync(candidate) && read(candidate),
    );
  };
  return { read, resolve };
};

const configChildren = (document) => ({
  extends: Array.isArray(document.extends) ? document.extends : [document.extends],
  references: (Array.isArray(document.references) ? document.references : []).map(
    (reference) => reference?.path,
  ),
});

// The config graph as a tree with one node per path. A stored type-aware
// baseline holds the hash of this form, so it stays the form for each
// config graph that fits in the visit budget. Returns undefined when the
// walk needs more visits.
const expandedConfigClosure = (root, reader, configFileName) => {
  const normalized = new Map();
  let visits = 0;
  let textLength = 0;
  const visit = (fileName, seen) => {
    const document = reader.read(fileName);
    if (!document) return null;
    visits += 1;
    if (visits > MAX_EXPANDED_CONFIG_VISITS) throw EXPANDED_WALK_STOPPED;
    const canonical = canonicalFileIdentity(fileName);
    if (seen.has(canonical)) {
      return { config: relativePath(root, canonical), cycle: true };
    }
    if (!normalized.has(canonical)) {
      const value = normalizedConfigValue(root, document);
      normalized.set(canonical, { value, size: JSON.stringify(value)?.length ?? 0 });
    }
    const { value, size } = normalized.get(canonical);
    textLength += size;
    if (textLength > MAX_EXPANDED_CONFIG_TEXT_LENGTH) throw EXPANDED_WALK_STOPPED;
    const nextSeen = new Set(seen).add(canonical);
    const closure = (specifiers) =>
      specifiers
        .map((specifier) => reader.resolve(fileName, specifier))
        .filter(Boolean)
        .map((resolved) => visit(resolved, nextSeen))
        .filter(Boolean)
        .toSorted((left, right) => compareText(left.config, right.config));
    const children = configChildren(document);
    return {
      config: relativePath(root, canonical),
      document: value,
      extends: closure(children.extends),
      references: closure(children.references),
    };
  };
  try {
    return visit(configFileName, new Set());
  } catch (error) {
    if (error === EXPANDED_WALK_STOPPED) return undefined;
    throw error;
  }
};

// The config graph with one visit per config: each config is digested once,
// and a parent holds the digest of each child. The work and the hashed text
// grow with the number of configs, not with the number of paths.
const digestedConfigClosure = (root, reader, configFileName) => {
  const digests = new Map();
  const active = new Set();
  const visit = (fileName) => {
    const document = reader.read(fileName);
    if (!document) return null;
    const canonical = canonicalFileIdentity(fileName);
    const config = relativePath(root, canonical);
    if (active.has(canonical)) return { config, cycle: true };
    const known = digests.get(canonical);
    if (known) return known;
    active.add(canonical);
    const closure = (specifiers) =>
      specifiers
        .map((specifier) => reader.resolve(fileName, specifier))
        .filter(Boolean)
        .map(visit)
        .filter(Boolean)
        .toSorted((left, right) => compareText(left.config, right.config));
    const children = configChildren(document);
    const node = {
      config,
      document: normalizedConfigValue(root, document),
      extends: closure(children.extends),
      references: closure(children.references),
    };
    active.delete(canonical);
    const entry = { config, digest: configDigest(node) };
    digests.set(canonical, entry);
    return entry;
  };
  return visit(configFileName);
};

const configDocumentClosure = (root, configFileName, { readScope } = {}) => {
  const reader = createConfigReader(readScope?.inScope ?? createScopeConfinementCheck(root));
  return (
    expandedConfigClosure(root, reader, configFileName) ??
    digestedConfigClosure(root, reader, configFileName)
  );
};

// The hash deliberately excludes the project's root file listing: base and
// head of a diff naturally differ in file membership (added or deleted
// files), and semantic evidence stays comparable as long as the
// configuration that produced it is the same. Configuration changes are
// covered by the compiler options and the config document closure
// (https://github.com/fallow-rs/fallow/issues/2102).
const effectiveProjectConfigHash = (root, project, options) => {
  const effective = {
    config: configPath(root, project),
    compiler_options: normalizedConfigValue(root, projectCompilerOptions(project)),
    config_document: configDocumentClosure(root, projectConfigFileName(project), options),
  };
  return configDigest(effective);
};

export const projectState = (root, project, source, options = {}) => {
  const { unresolvedRequests, matchedOversized, warningSpecifiers, hidden } =
    collectProjectUnresolvedRequests(root, project, options);
  const diagnostics = structuralDiagnostics(project, matchedOversized);
  const localDiagnosticCount = diagnostics.filter(({ diagnostic }) =>
    isProjectLocalDiagnostic(project, diagnostic),
  ).length;
  const hasLocalDiagnostics = localDiagnosticCount > 0;
  const svelteVirtualModuleGap = !hasLocalDiagnostics && hasSvelteVirtualModuleGap(project);
  const reasonCode = hasLocalDiagnostics
    ? "blocking-diagnostics"
    : svelteVirtualModuleGap
      ? "svelte-virtual-module-exports"
      : diagnostics.length > 0
        ? "blocking-diagnostics"
        : null;
  const blockingDiagnostics =
    reasonCode === "blocking-diagnostics"
      ? sampleBlockingDiagnostics(root, project, diagnostics)
      : [];
  return {
    project,
    _unresolvedWarningSpecifiers: warningSpecifiers,
    _hiddenRequests: hidden,
    config: configPath(root, project),
    effective_config_hash: effectiveProjectConfigHash(root, project, options),
    source,
    status: reasonCode === null ? "complete" : "unavailable",
    reason_code: reasonCode,
    blocking_diagnostic_count: reasonCode === "blocking-diagnostics" ? diagnostics.length : 0,
    ...(blockingDiagnostics.length > 0 ? { blocking_diagnostics: blockingDiagnostics } : {}),
    ...(unresolvedRequests !== null ? { unresolved_requests: unresolvedRequests } : {}),
    source_file_count: project.program.getSourceFileNames().length,
    program_reused: false,
  };
};

export const projectResult = ({
  project: _project,
  _unresolvedWarningSpecifiers: _warningSpecifiers,
  _hiddenRequests: _hidden,
  ...state
}) => state;
