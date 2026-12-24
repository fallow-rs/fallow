import path from "node:path";

import {
  ast,
  isInferredProject,
  projectConfigFileName,
  projectRootFiles,
  sync,
} from "./backend.mjs";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { originalLocation } from "./original-position.mjs";

const { SymbolFlags } = sync;
const {
  isClassDeclaration,
  isClassExpression,
  isEnumDeclaration,
  isExportAssignment,
  isExportDeclaration,
  isExportSpecifier,
  isFunctionDeclaration,
  isGetAccessorDeclaration,
  isIdentifier,
  isInterfaceDeclaration,
  isMethodDeclaration,
  isMethodSignatureDeclaration,
  isModuleDeclaration,
  isNamedExports,
  isNamespaceExport,
  isPropertyDeclaration,
  isPropertySignatureDeclaration,
  isSetAccessorDeclaration,
  isSourceFile,
  isTypeAliasDeclaration,
  isVariableDeclaration,
} = ast;

const DECLARATION_KIND_RULES = [
  [[isClassDeclaration, isClassExpression], "class"],
  [[isInterfaceDeclaration], "interface"],
  [[isTypeAliasDeclaration], "type_alias"],
  [[isEnumDeclaration], "enum"],
  [[isFunctionDeclaration], "function"],
  [[isModuleDeclaration], "namespace"],
  [[isVariableDeclaration], "variable"],
  [
    [
      isMethodDeclaration,
      isMethodSignatureDeclaration,
      isGetAccessorDeclaration,
      isSetAccessorDeclaration,
    ],
    "class_method",
  ],
  [[isPropertyDeclaration, isPropertySignatureDeclaration], "class_property"],
];
const TYPE_ONLY_DECLARATIONS = [
  isInterfaceDeclaration,
  isTypeAliasDeclaration,
  isPropertySignatureDeclaration,
];
const DUAL_NAMESPACE_DECLARATIONS = [
  isClassDeclaration,
  isClassExpression,
  isEnumDeclaration,
  isSourceFile,
];
const DECLARATION_OWNER_NODES = [isClassDeclaration, isClassExpression, isInterfaceDeclaration];
const DEFAULT_EXPORT_NAME = "default";

const slash = (value) => value.split(path.sep).join("/");
const matchesAny = (node, checks) => checks.some((check) => check(node));

export const relativePath = (root, fileName) =>
  slash(path.relative(canonicalFileIdentity(root), canonicalFileIdentity(fileName)));

export const sourceFileIdentity = (sourceFile) => canonicalFileIdentity(sourceFile.fileName);

const positions = (node) => {
  const sourceFile = node.getSourceFile();
  const nodes = node.name ? [node, node.name] : [node];
  return nodes.map((candidate) => {
    const start = candidate.getStart(sourceFile);
    const { line } = sourceFile.getLineAndCharacterOfPosition(start);
    const lineStart = sourceFile.getPositionOfLineAndCharacter(line, 0);
    return {
      line: line + 1,
      col: Buffer.byteLength(sourceFile.text.slice(lineStart, start), "utf8"),
    };
  });
};

export const nodeText = (node) => node?.text;

const declarationKind = (node) =>
  DECLARATION_KIND_RULES.find(([checks]) => matchesAny(node, checks))?.[1];

export const declarationNamespaces = (node) =>
  matchesAny(node, TYPE_ONLY_DECLARATIONS)
    ? new Set(["type"])
    : new Set(matchesAny(node, DUAL_NAMESPACE_DECLARATIONS) ? ["type", "value"] : ["value"]);

export const declarationName = (node) => node.name?.text;

const ownerName = (node) => {
  if (!node) return null;
  if (matchesAny(node, DECLARATION_OWNER_NODES)) return nodeText(node.name) ?? null;
  return ownerName(node.parent);
};

const declarationOwner = (node) => ownerName(node.parent);

export const ownerDeclaration = (node) => {
  let current = node?.parent;
  while (current) {
    if (matchesAny(current, DECLARATION_OWNER_NODES)) return current;
    current = current.parent;
  }
  return undefined;
};

export const isDeclaration = (node) => declarationKind(node) !== undefined;

export const isExportAnchor = (node) => isExportSpecifier(node) || isNamespaceExport(node);

const visit = (node, callback) => {
  callback(node);
  node.forEachChild((child) => {
    visit(child, callback);
    return undefined;
  });
};

const declarationIndexes = new WeakMap();

const anchorKey = ({ declarationKind: kind, localName, exportedName, owner, line, col }) =>
  [kind, localName, exportedName, owner ?? "", line, col].join("\0");

const setExportAnchor = (index, node, localName, exportedName, owner, position) => {
  index.set(
    anchorKey({
      declarationKind: "export",
      localName,
      exportedName,
      owner,
      ...position,
    }),
    node,
  );
};

const exportSpecifierNames = (node) => {
  const exportedName = nodeText(node.name);
  return {
    exportedName,
    localName: nodeText(node.propertyName) ?? exportedName,
  };
};

const exportSpecifierPositions = (node) =>
  [node, node.name, node.propertyName].filter(Boolean).flatMap((candidate) => positions(candidate));

const indexExportPosition = (index, node, names, position) => {
  for (const localName of new Set([names.localName, names.exportedName])) {
    setExportAnchor(index, node, localName, names.exportedName, null, position);
  }
};

const indexExportSpecifier = (index, node) => {
  const names = exportSpecifierNames(node);
  exportSpecifierPositions(node).forEach((position) =>
    indexExportPosition(index, node, names, position),
  );
};

const indexNamespaceExport = (index, node) => {
  const exportedName = nodeText(node.name);
  if (!exportedName) return;
  [node.parent, node]
    .flatMap((candidate) => positions(candidate))
    .forEach((position) =>
      indexExportPosition(index, node, { localName: exportedName, exportedName }, position),
    );
};

const defaultModifierFor = (node) =>
  node.modifiers?.find((modifier) => modifier.getText(node.getSourceFile()) === "default");

const indexNamedDeclaration = (index, node, localName, owners) => {
  for (const position of positions(node)) {
    for (const owner of owners) {
      const common = { localName, exportedName: localName, owner, ...position };
      index.set(anchorKey({ declarationKind: declarationKind(node), ...common }), node);
      index.set(anchorKey({ declarationKind: "export", ...common }), node);
    }
  }
};

const indexDefaultDeclaration = (index, node, localName, defaultModifier) => {
  if (!defaultModifier) return;
  for (const position of [...positions(node), ...positions(defaultModifier)]) {
    for (const identityLocalName of new Set([localName, "default"])) {
      setExportAnchor(index, node, identityLocalName, "default", declarationOwner(node), position);
    }
  }
};

const declarationLocalName = (node, defaultModifier) =>
  declarationName(node) ?? (defaultModifier ? "default" : undefined);

const isDefaultExportSpecifier = (element) =>
  !element.isTypeOnly && nodeText(element.name) === DEFAULT_EXPORT_NAME;

const localDefaultExportSpecifierNames = (statement) => {
  if (!isExportDeclaration(statement) || statement.moduleSpecifier || statement.isTypeOnly) {
    return [];
  }
  if (!statement.exportClause || !isNamedExports(statement.exportClause)) return [];
  return statement.exportClause.elements
    .filter(isDefaultExportSpecifier)
    .map((element) => nodeText(element.propertyName))
    .filter(Boolean);
};

const exportAssignmentName = (statement) =>
  isExportAssignment(statement) && !statement.isExportEquals && isIdentifier(statement.expression)
    ? [statement.expression.text]
    : [];

const defaultExportNameSets = new WeakMap();

/**
 * Local names that `export default Name;` or `export { Name as default };`
 * export. Only a module-scope binding can carry such a name.
 */
const defaultExportedLocalNames = (sourceFile) => {
  const cached = defaultExportNameSets.get(sourceFile);
  if (cached) return cached;
  const names = new Set(
    sourceFile.statements.flatMap((statement) => [
      ...exportAssignmentName(statement),
      ...localDefaultExportSpecifierNames(statement),
    ]),
  );
  defaultExportNameSets.set(sourceFile, names);
  return names;
};

const isDefaultExportedOwner = (owner, defaultLocalNames) => {
  if (!owner || !isClassDeclaration(owner) || !isSourceFile(owner.parent)) return false;
  if (defaultModifierFor(owner)) return true;
  const name = nodeText(owner.name);
  return name !== undefined && defaultLocalNames.has(name);
};

/**
 * The syntactic pass names a member of the default-exported class after the
 * export (`default.update`), so its member query carries the owner `default`.
 * The member keeps its exact position in the key, so the extra owner name can
 * only match a member of that one class.
 */
const declarationOwners = (node, defaultLocalNames) => {
  const owner = declarationOwner(node);
  return isDefaultExportedOwner(ownerDeclaration(node), defaultLocalNames) &&
    owner !== DEFAULT_EXPORT_NAME
    ? [owner, DEFAULT_EXPORT_NAME]
    : [owner];
};

const indexDeclarationNode = (index, node, defaultLocalNames) => {
  if (!isDeclaration(node)) return;
  const defaultModifier = defaultModifierFor(node);
  const localName = declarationLocalName(node, defaultModifier);
  if (!localName) return;
  indexNamedDeclaration(index, node, localName, declarationOwners(node, defaultLocalNames));
  indexDefaultDeclaration(index, node, localName, defaultModifier);
};

const declarationIndex = (sourceFile) => {
  const cached = declarationIndexes.get(sourceFile);
  if (cached) return cached;
  const index = new Map();
  const defaultLocalNames = defaultExportedLocalNames(sourceFile);
  visit(sourceFile, (node) => {
    if (isExportSpecifier(node)) {
      indexExportSpecifier(index, node);
      return;
    }
    if (isNamespaceExport(node)) {
      indexNamespaceExport(index, node);
      return;
    }
    indexDeclarationNode(index, node, defaultLocalNames);
  });
  declarationIndexes.set(sourceFile, index);
  return index;
};

export const findDeclaration = (sourceFile, identity) => {
  const anchor = declarationIndex(sourceFile).get(anchorKey(identity));
  if (!anchor || isExportAnchor(anchor)) return anchor;
  return declarationNamespaces(anchor).has(identity.namespace) ? anchor : undefined;
};

export const symbolForDeclaration = (project, declaration) =>
  project.checker.getSymbolAtLocation(declaration.name ?? declaration);

export const resolveAlias = (checker, symbol) => {
  if (!symbol) return undefined;
  const seen = new Set();
  let current = symbol;
  while ((current.flags & SymbolFlags.Alias) !== 0 && !seen.has(current)) {
    seen.add(current);
    const aliased = checker.getAliasedSymbol(current);
    if (checker.isUnknownSymbol(aliased) || aliased === current) return current;
    current = aliased;
  }
  return current;
};

export const declarationsForSymbol = (project, symbol) =>
  (symbol?.declarations ?? []).map((handle) => handle.resolve(project)).filter(Boolean);

export const stableDeclarationKey = (node, namespace = "value") => {
  const first = positions(node)[0];
  return [
    sourceFileIdentity(node.getSourceFile()),
    namespace,
    declarationKind(node) ?? "unknown",
    declarationName(node) ?? "default",
    first.line,
    first.col,
    declarationOwner(node) ?? "",
  ].join("\0");
};

export const stableSymbolIdentity = (root, declaration, namespace, exportedName) => {
  const sourceFile = declaration.getSourceFile();
  const position = originalLocation(sourceFile, declaration.getStart(sourceFile));
  return {
    path: relativePath(root, sourceFile.fileName),
    namespace,
    declaration_kind: declarationKind(declaration) ?? "unknown",
    exported_name: exportedName,
    local_name: declarationName(declaration) ?? exportedName,
    line: position.line,
    col: position.col,
    owner: declarationOwner(declaration),
  };
};

/**
 * The owner name of the query when the index accepts it for the declaration,
 * so the response keeps the owner that the client asked for. Otherwise the
 * owner that the declaration has in the source.
 */
const queryOwner = (declaration, requestedOwner) => {
  const owners = declarationOwners(
    declaration,
    defaultExportedLocalNames(declaration.getSourceFile()),
  );
  return owners.includes(requestedOwner) ? requestedOwner : owners[0];
};

export const semanticQueryIdentity = (root, query, resolved) => {
  const requestedPath = slash(path.relative(path.resolve(root), query.symbol.absolutePath));
  if (query.symbol.declarationKind !== "export") {
    const identity = stableSymbolIdentity(
      root,
      resolved.declaration,
      query.symbol.namespace,
      query.symbol.exportedName,
    );
    const sameFile =
      sourceFileIdentity(resolved.declaration.getSourceFile()) ===
      canonicalFileIdentity(query.symbol.absolutePath);
    return {
      ...identity,
      ...(sameFile ? { path: requestedPath } : {}),
      owner: queryOwner(resolved.declaration, query.symbol.owner),
    };
  }
  return {
    path: requestedPath,
    namespace: query.symbol.namespace,
    declaration_kind: query.symbol.declarationKind,
    exported_name: query.symbol.exportedName,
    local_name: query.symbol.localName,
    line: query.symbol.line,
    col: query.symbol.col,
    owner: query.symbol.owner,
  };
};

export const isProjectSource = (project, sourceFile) =>
  Boolean(sourceFile) &&
  !sourceFile.isDeclarationFile &&
  !project.program.isSourceFileDefaultLibrary(sourceFile) &&
  !project.program.isSourceFileFromExternalLibrary(sourceFile);

// Each `getSourceFile` call transfers a file from the checker. A file below a
// node_modules directory of the project and a declaration file are never
// project sources, so their names skip the transfer. The node_modules test
// uses the path relative to the tsconfig directory, because the project itself
// can live below node_modules, and it keeps each root file that `include`
// names. TypeScript matches declaration suffixes case-sensitively.
// `isProjectSource` still checks every remaining file.
const NODE_MODULES_PATH = /(?:^|[\\/])node_modules[\\/]/u;
const DECLARATION_FILE_NAME = /\.d\.(?:[cm]?ts|[^./\\]+\.ts)$/u;
const sourceFilesByProgram = new WeakMap();

const sourceNameFilter = (project) => {
  const configFileName = projectConfigFileName(project);
  const configDirectory = isInferredProject(project) ? null : path.dirname(configFileName);
  const rootFiles = new Set(projectRootFiles(project));
  const belowNodeModules = (fileName) =>
    configDirectory !== null &&
    !rootFiles.has(fileName) &&
    NODE_MODULES_PATH.test(path.relative(configDirectory, fileName));
  return (fileName) => !DECLARATION_FILE_NAME.test(fileName) && !belowNodeModules(fileName);
};

/** The project source files of a program, read one time for each program. */
export const projectSourceFiles = (project) => {
  const cached = sourceFilesByProgram.get(project.program);
  if (cached) return cached;
  const sourceFiles = project.program
    .getSourceFileNames()
    .filter(sourceNameFilter(project))
    .map((fileName) => project.program.getSourceFile(fileName))
    .filter((sourceFile) => isProjectSource(project, sourceFile));
  sourceFilesByProgram.set(project.program, sourceFiles);
  return sourceFiles;
};

const projectExportIndexes = new WeakMap();

const exportedDeclarations = (project, sourceFile) => {
  const moduleSymbol = project.checker.getSymbolAtLocation(sourceFile);
  if (!moduleSymbol) return [];
  return project.checker.getExportsOfModule(moduleSymbol).flatMap((exported) => {
    const target = resolveAlias(project.checker, exported);
    return declarationsForSymbol(project, target).flatMap((declaration) =>
      [...declarationNamespaces(declaration)].map((namespace) => ({
        exportedName: exported.name,
        declaration,
        namespace,
      })),
    );
  });
};

const exportIndexKey = ({ exportedName, declaration, namespace }) =>
  `${exportedName}\0${stableDeclarationKey(declaration, namespace)}`;

export const projectExportIndex = (project) => {
  const cached = projectExportIndexes.get(project);
  if (cached) return cached;
  const index = new Set(
    projectSourceFiles(project).flatMap((sourceFile) =>
      exportedDeclarations(project, sourceFile).map(exportIndexKey),
    ),
  );
  projectExportIndexes.set(project, index);
  return index;
};
