/**
 * The mutations of the warm parity harness. Each one gets its own generator
 * and picks from the inventory of the start tree, so a shorter sequence keeps
 * the targets of the steps that stay. A mutation that does not apply to the
 * current tree returns `null`.
 */

import { basename, dirname, extname, posix } from "node:path";

const NAMES = ["wpa", "wpb", "wpc"];
const TOOL_PACKAGES = [
  "eslint",
  "jest",
  "next",
  "nuxt",
  "playwright",
  "prettier",
  "react",
  "storybook",
  "tailwindcss",
  "typescript",
  "vite",
  "vitest",
  "webpack",
  "@wp/scoped",
  "wp-missing",
];
const PLUGIN_FILES = [
  [
    "vite.config.ts",
    (target) =>
      `export default { build: { lib: { entry: "${target}" } }, resolve: { alias: { "~wp": "./src" } } };\n`,
  ],
  [
    "vitest.config.ts",
    (target) =>
      `export default { test: { setupFiles: ["${target}"], include: ["**/*.wpspec.ts"] } };\n`,
  ],
  [
    "jest.config.js",
    (target) => `module.exports = { setupFiles: ["<rootDir>/${target}"], preset: "wp-preset" };\n`,
  ],
  ["next.config.js", () => `module.exports = { transpilePackages: ["wp-missing"] };\n`],
  ["webpack.config.js", (target) => `module.exports = { entry: "./${target}" };\n`],
  ["playwright.config.ts", () => `export default { testDir: "./src" };\n`],
  [".eslintrc.json", () => `{ "extends": ["wp-missing"], "plugins": ["@wp/scoped"] }\n`],
  ["eslint.config.js", (target) => `import "./${target}";\nexport default [];\n`],
  [
    ".storybook/main.ts",
    () => `export default { stories: ["../**/*.tsx"], addons: ["wp-missing"] };\n`,
  ],
  ["postcss.config.js", () => `module.exports = { plugins: { "wp-missing": {} } };\n`],
  [".babelrc", () => `{ "presets": ["wp-missing"] }\n`],
  ["knexfile.js", (target) => `require("./${target}");\n`],
];

const stripComments = (text) =>
  text
    .replace(/^\s*\/\/.*$/gm, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/,(\s*[}\]])/g, "$1");

const readJson = (tree, path) => {
  const text = tree.read(path);
  if (text === null) return null;
  for (const candidate of [text, stripComments(text)]) {
    try {
      const value = JSON.parse(candidate);
      if (value && typeof value === "object" && !Array.isArray(value)) return value;
    } catch {
      // Try the next reading. A file that is no JSON gives `null`.
    }
  }
  return null;
};

const writeJson = (tree, path, value) => tree.write(path, `${JSON.stringify(value, null, 2)}\n`);

/** Pick a path, with a preference for the package in focus. */
const pickPath = ({ focus, rng }, paths) => {
  const near = focus ? paths.filter((path) => path.startsWith(`${focus}/`)) : [];
  return near.length > 0 && rng.chance(70) ? rng.pick(near) : rng.pick(paths);
};

const inDir = (dir, name) => (dir ? `${dir}/${name}` : name);
const parentOf = (path) => (dirname(path) === "." ? "" : dirname(path));

const relativeSource = (context, dir) => {
  const below = context.files.sources.filter((path) => !dir || path.startsWith(`${dir}/`));
  const source = context.rng.pick(below.length > 0 ? below : context.files.sources);
  if (!source) return "src/index.ts";
  return posix.relative(dir || ".", source) || source;
};

const packageName = ({ files, rng }) =>
  files.dependencyNames.length > 0 && rng.chance(50)
    ? rng.pick(files.dependencyNames)
    : rng.pick(TOOL_PACKAGES);

const editSource = (context, change) => {
  const path = pickPath(context, context.files.sources);
  if (!path) return null;
  const text = context.tree.read(path);
  if (text === null) return null;
  const next = change(text, path);
  return next !== null && next !== text && context.tree.write(path, next) ? path : null;
};

/** Put `line` into a script block when the file has one. */
const insertLine = (text, path, line, atEnd) => {
  if (/\.(?:vue|svelte)$/.test(path)) {
    const tag = /<script[^>]*>/i.exec(text);
    if (!tag) return `<script>\n${line}\n</script>\n${text}`;
    const at = tag.index + tag[0].length;
    return `${text.slice(0, at)}\n${line}${text.slice(at)}`;
  }
  if (path.endsWith(".astro"))
    return text.startsWith("---")
      ? text.replace("---", `---\n${line}`)
      : `---\n${line}\n---\n${text}`;
  return atEnd ? `${text}\n${line}\n` : `${line}\n${text}`;
};

const swapStringLiteral = (context, path) => {
  const text = context.tree.read(path);
  if (text === null) return null;
  const literals = [...text.matchAll(/(["'])((?:(?!\1)[^\\\n])+)\1/g)];
  const literal = context.rng.pick(literals);
  if (!literal) return null;
  const replacement = context.rng.pick([
    `./${relativeSource(context, parentOf(path))}`,
    packageName(context),
    `${literal[2]}x`,
    context.rng.pick(literals)[2],
  ]);
  const start = literal.index + 1;
  const next = text.slice(0, start) + replacement + text.slice(start + literal[2].length);
  return next !== text && context.tree.write(path, next)
    ? `${path}: ${literal[2]} -> ${replacement}`
    : null;
};

const editManifest = (context, change) => {
  const path = pickPath(context, context.files.manifests);
  if (!path) return null;
  const manifest = readJson(context.tree, path);
  if (!manifest) return null;
  const detail = change(manifest, parentOf(path));
  return detail !== null && writeJson(context.tree, path, manifest) ? `${path}: ${detail}` : null;
};

const editTsconfig = (context, change) => {
  const path = pickPath(context, context.files.tsconfigs);
  if (!path) return null;
  const config = readJson(context.tree, path);
  if (!config) return null;
  const detail = change(config, parentOf(path));
  return detail !== null && writeJson(context.tree, path, config) ? `${path}: ${detail}` : null;
};

const editFallowConfig = (context, change) => {
  const existing = context.files.fallowConfigs.find((path) => !path.includes("/"));
  if (existing?.endsWith(".toml")) return null;
  const path = existing ?? ".fallowrc.json";
  const config = context.tree.exists(path) ? readJson(context.tree, path) : {};
  if (!config) return null;
  const detail = change(config);
  return detail !== null && writeJson(context.tree, path, config) ? `${path}: ${detail}` : null;
};

const installPath = ({ files, rng }, name) =>
  inDir(rng.chance(70) ? "" : (rng.pick(files.packageDirs) ?? ""), `node_modules/${name}`);

const newSource = ({ rng }, sibling) =>
  rng.pick([
    `export const ${rng.pick(NAMES)} = 1;\n`,
    sibling ? `import "./${sibling}";\nexport const ${rng.pick(NAMES)} = 2;\n` : "export {};\n",
    `import value from "${rng.pick(TOOL_PACKAGES)}";\nconsole.log(value);\n`,
    "export default {};\n",
  ]);

const appendText = (context, paths, lines) => {
  const path = pickPath(context, paths);
  if (!path) return null;
  const text = context.tree.read(path);
  if (text === null) return null;
  const line = context.rng.pick(lines(path));
  return context.tree.write(path, `${text.replace(/\n*$/, "\n")}${line}\n`)
    ? `${path}: ${line.trim()}`
    : null;
};

const toggleFlag = (context, flags) => {
  if (context.run.args.includes(flags[0])) return null;
  const at = context.run.flags.findIndex((flag) => flag[0] === flags[0] && flag[1] === flags[1]);
  if (at < 0) context.run.flags.push(flags);
  else context.run.flags.splice(at, 1);
  return flags.join(" ");
};

const sourceDir = (context, other) => {
  const path = pickPath(
    context,
    context.files.sources.filter((source) => parentOf(source) && parentOf(source) !== other),
  );
  return path ? parentOf(path) : null;
};

/**
 * Run warm on settled files, so the caches hold the resolutions through the
 * link at `path`. Then remove the link or point it at `other`.
 */
const changeLink = async (context, path, other) => {
  await context.settleAfterChange();
  await context.warm();
  if (context.rng.chance(40)) return context.tree.remove(path) ? `remove ${path}` : null;
  const target = posix.relative(parentOf(path) || ".", other) || ".";
  return context.tree.link(path, target) ? `${path} -> ${target}` : null;
};

/** Every mutation, by name. The value applies it and returns a description. */
export const MUTATIONS = {
  "edit-body": (context) =>
    editSource(context, (text, path) =>
      insertLine(
        text,
        path,
        context.rng.pick([
          "void 0;",
          "console.log(process.env.WP_FLAG);",
          "if (1) { console.log(2); }",
        ]),
        true,
      ),
    ),
  "edit-empty": (context) => editSource(context, () => context.rng.pick(["", "export {};\n"])),
  "edit-exports": (context) =>
    editSource(context, (text, path) =>
      context.rng.chance(50)
        ? insertLine(text, path, `export const ${context.rng.pick(NAMES)} = 1;`, true)
        : text.replace(/\bexport (const|function|class|type|interface|enum) /, "$1 "),
    ),
  "edit-export-name": (context) =>
    editSource(context, (text) =>
      text.replace(/\bexport const ([A-Za-z])\w*/, (match) => `${match}Wp`),
    ),
  "edit-imports": (context) =>
    editSource(context, (text, path) => {
      const name = context.rng.pick(NAMES);
      return context.rng.pick([
        () => insertLine(text, path, `import "./${name}";`, false),
        () =>
          insertLine(text, path, `import * as wpNs from "./${name}"; console.log(wpNs);`, false),
        () =>
          insertLine(
            text,
            path,
            `import wpValue from "${packageName(context)}"; console.log(wpValue);`,
            false,
          ),
        () => text.replace(/^import .*$/m, ""),
      ])();
    }),
  "edit-suppression": (context) =>
    editSource(context, (text, path) =>
      insertLine(text, path, "// fallow-ignore-file unused-export", false),
    ),
  "touch-source": (context) => {
    const path = pickPath(context, context.files.sources);
    return path && context.tree.touch(path) ? path : null;
  },
  "same-size-edit": (context) => {
    const path = pickPath(context, [
      ...context.files.sources,
      ...context.files.manifests,
      ...context.files.configs,
      ...context.files.tsconfigs,
    ]);
    const text = path && context.tree.read(path);
    if (!text) return null;
    const words = [
      ...text.matchAll(/\b(?:export|import|src|index|dependencies|paths|entry|[a-z]{4,})\b/g),
    ];
    const word = context.rng.pick(words);
    if (!word) return null;
    const last = word.index + word[0].length - 1;
    const next = `${text.slice(0, last)}${text[last] === "q" ? "z" : "q"}${text.slice(last + 1)}`;
    return context.tree.write(path, next, { keepTimes: true }) ? `${path}: ${word[0]}` : null;
  },
  "edit-twice": async (context) => {
    const path = pickPath(context, [
      ...context.files.sources,
      ...context.files.manifests,
      ...context.files.tsconfigs,
    ]);
    const text = path && context.tree.read(path);
    if (text === null || text === undefined) return null;
    const json = /\.jsonc?$/.test(path);
    const variant = (letter) =>
      json
        ? text.replace(/"([a-z])/, `"${letter}`)
        : insertLine(
            text,
            path,
            `export const wpTwice${letter} = 1; import "./wp${letter}";`,
            true,
          );
    if (!context.tree.write(path, variant("b"))) return null;
    await context.warm();
    context.tree.write(path, variant("c"), { keepTimes: context.rng.chance(50) });
    return path;
  },
  "add-source": (context) => {
    const near = pickPath(context, context.files.sources);
    if (!near) return null;
    const dir = parentOf(near);
    const extension = context.rng.pick([
      extname(near),
      ".ts",
      ".tsx",
      ".js",
      ".d.ts",
      ".json",
      "",
      ".test.ts",
      ".css",
    ]);
    const name = context.rng.pick([
      ...NAMES,
      "index",
      "setup",
      "page",
      `${basename(near, extname(near))}`,
    ]);
    const path = inDir(
      dir,
      context.rng.chance(20) ? `${name}/index${extension}` : `${name}${extension}`,
    );
    if (context.tree.exists(path)) return null;
    return context.tree.write(path, newSource(context, basename(near, extname(near))))
      ? path
      : null;
  },
  "add-ignored-output": (context) => {
    const dir = context.rng.pick(context.files.packageDirs) ?? "";
    const path = inDir(
      dir,
      context.rng.pick(["dist/index.js", "dist/index.d.ts", "build/index.js", "lib/index.js"]),
    );
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    return context.tree.write(path, "export const built = 1;\n") ? path : null;
  },
  "delete-source": (context) => {
    const path = pickPath(context, context.files.sources);
    return path && context.tree.remove(path) ? path : null;
  },
  "rename-source": (context) => {
    const path = pickPath(context, context.files.sources);
    if (!path) return null;
    const to = inDir(parentOf(path), `${context.rng.pick(NAMES)}${extname(path)}`);
    return context.tree.rename(path, to) ? `${path} -> ${to}` : null;
  },
  "rename-directory": (context) => {
    const path = pickPath(context, context.files.sources);
    const dir = path && parentOf(path);
    if (!dir) return null;
    return context.tree.rename(dir, `${dir}-${context.rng.pick(NAMES)}`) ? dir : null;
  },
  "move-between-workspaces": (context) => {
    const path = pickPath(context, context.files.sources);
    const target = context.rng.pick(context.files.packageDirs);
    if (!path || target === undefined) return null;
    const to = inDir(target, context.rng.chance(50) ? `src/${basename(path)}` : basename(path));
    return context.tree.rename(path, to) ? `${path} -> ${to}` : null;
  },
  "manifest-dependency": (context) =>
    editManifest(context, (manifest) => {
      const field = context.rng.pick([
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
      ]);
      const names = Object.keys(manifest[field] ?? {});
      if (names.length > 0 && context.rng.chance(50)) {
        const name = context.rng.pick(names);
        delete manifest[field][name];
        return `remove ${field}.${name}`;
      }
      const name = packageName(context);
      manifest[field] = { ...manifest[field], [name]: "^1.0.0" };
      return `add ${field}.${name}`;
    }),
  "manifest-entry": (context) =>
    editManifest(context, (manifest, dir) => {
      const target = `./${relativeSource(context, dir)}`;
      const field = context.rng.pick([
        "exports",
        "bin",
        "main",
        "module",
        "types",
        "imports",
        "browser",
        "files",
      ]);
      const values = {
        bin: { wp: target },
        exports: context.rng.pick([
          target,
          { ".": target },
          { "./*": "./src/*.ts" },
          { ".": { import: target, types: "./wpa.d.ts" } },
        ]),
        files: ["src"],
        imports: { "#wp": target },
      };
      if (manifest[field] !== undefined && context.rng.chance(40)) delete manifest[field];
      else manifest[field] = values[field] ?? target;
      return `${field} = ${JSON.stringify(manifest[field])}`;
    }),
  "manifest-scripts": (context) =>
    editManifest(context, (manifest, dir) => {
      const names = Object.keys(manifest.scripts ?? {});
      if (names.length > 0 && context.rng.chance(40)) {
        const name = context.rng.pick(names);
        delete manifest.scripts[name];
        return `remove scripts.${name}`;
      }
      const command = context.rng.pick([
        `node ${relativeSource(context, dir)}`,
        `vite build --config ${relativeSource(context, dir)}`,
        `wp-tool ${relativeSource(context, dir)}`,
        `npm run ${context.rng.pick(names) ?? "build"} && tsx ${relativeSource(context, dir)}`,
        packageName(context),
      ]);
      manifest.scripts = {
        ...manifest.scripts,
        [context.rng.pick(["wp", "build", "test"])]: command,
      };
      return command;
    }),
  "manifest-workspaces": (context) => {
    const manifest = readJson(context.tree, "package.json");
    if (!manifest) return null;
    const dir = context.rng.pick(context.files.packageDirs.filter(Boolean));
    manifest.workspaces = context.rng.pick([
      ["packages/*"],
      dir ? [dir] : [],
      ["**"],
      ["packages/*", "apps/*", `!${dir}`],
    ]);
    return writeJson(context.tree, "package.json", manifest)
      ? JSON.stringify(manifest.workspaces)
      : null;
  },
  "manifest-tool-field": (context) =>
    editManifest(context, (manifest, dir) => {
      const target = relativeSource(context, dir);
      const [field, value] = context.rng.pick([
        ["jest", { setupFiles: [`./${target}`] }],
        ["eslintConfig", { extends: ["wp-missing"] }],
        ["babel", { presets: ["@wp/scoped"] }],
        ["type", manifest.type === "module" ? "commonjs" : "module"],
        ["name", `${manifest.name ?? "wp"}-renamed`],
        ["sideEffects", false],
        ["prettier", "wp-missing"],
      ]);
      manifest[field] = value;
      return field;
    }),
  "manifest-presence": (context) => {
    const near = pickPath(context, context.files.sources);
    const path = context.rng.chance(50)
      ? pickPath(context, context.files.manifests)
      : near && inDir(parentOf(near), "package.json");
    if (!path) return null;
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    return writeJson(context.tree, path, {
      dependencies: { "wp-missing": "1.0.0" },
      name: "wp-nested",
      type: "module",
    })
      ? `add ${path}`
      : null;
  },
  "manifest-literal": (context) => {
    const path = pickPath(context, context.files.manifests);
    return path ? swapStringLiteral(context, path) : null;
  },
  "tsconfig-paths": (context) =>
    editTsconfig(context, (config, dir) => {
      const options = (config.compilerOptions ??= {});
      const keys = Object.keys(options.paths ?? {});
      if (keys.length > 0 && context.rng.chance(50)) {
        const key = context.rng.pick(keys);
        if (context.rng.chance(50)) delete options.paths[key];
        else options.paths[key] = [`./${relativeSource(context, dir)}`];
        return `change paths.${key}`;
      }
      options.paths = {
        ...options.paths,
        "~wp/*": ["./src/*"],
        "@/*": [`./${parentOf(relativeSource(context, dir))}/*`],
      };
      return "add paths";
    }),
  "tsconfig-scope": (context) =>
    editTsconfig(context, (config, dir) => {
      const field = context.rng.pick(["include", "exclude", "files"]);
      config[field] = context.rng.pick([["src"], [], ["**/*.ts"], [relativeSource(context, dir)]]);
      return `${field} = ${JSON.stringify(config[field])}`;
    }),
  "tsconfig-options": (context) =>
    editTsconfig(context, (config) => {
      const [key, value] = context.rng.pick([
        ["baseUrl", "./src"],
        ["jsx", "react-jsx"],
        ["jsxImportSource", "preact"],
        ["outDir", "dist"],
        ["rootDir", "src"],
        ["experimentalDecorators", true],
        ["emitDecoratorMetadata", true],
        ["verbatimModuleSyntax", true],
        ["allowJs", true],
        ["types", ["wp-missing"]],
      ]);
      config.compilerOptions = { ...config.compilerOptions, [key]: value };
      return key;
    }),
  "tsconfig-link": (context) =>
    editTsconfig(context, (config, dir) => {
      const other = context.rng.pick(context.files.tsconfigs);
      const target = posix.relative(dir || ".", other);
      const spelled = target.startsWith(".") ? target : `./${target}`;
      if (context.rng.chance(50))
        config.extends = context.rng.pick([spelled, "./tsconfig.wp.json", undefined]);
      else config.references = [{ path: context.rng.pick([spelled, "./src"]) }];
      return `${config.extends} ${JSON.stringify(config.references)}`;
    }),
  "tsconfig-presence": (context) => {
    const near = pickPath(context, context.files.sources);
    const path = context.rng.chance(40)
      ? pickPath(context, context.files.tsconfigs)
      : near && inDir(parentOf(near), context.rng.pick(["tsconfig.json", "tsconfig.wp.json"]));
    if (!path) return null;
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    return writeJson(context.tree, path, {
      compilerOptions: { baseUrl: ".", paths: { "@/*": ["./*"] } },
    })
      ? `add ${path}`
      : null;
  },
  "plugin-config-literal": (context) => {
    const path = pickPath(context, context.files.configs);
    return path ? swapStringLiteral(context, path) : null;
  },
  "plugin-config-presence": (context) => {
    if (context.files.configs.length > 0 && context.rng.chance(40)) {
      const path = pickPath(context, context.files.configs);
      return context.tree.remove(path) ? `remove ${path}` : null;
    }
    const dir = context.rng.chance(60) ? (context.focus ?? "") : "";
    const [name, content] = context.rng.pick(PLUGIN_FILES);
    const path = inDir(dir, name);
    return context.tree.write(path, content(relativeSource(context, dir))) ? `write ${path}` : null;
  },
  "command-file": (context) =>
    appendText(context, context.files.commandFiles, () => [
      `      - run: node ${relativeSource(context, "")}`,
      `node ${relativeSource(context, "")}`,
      `npx ${packageName(context)}`,
    ]),
  "command-file-presence": (context) => {
    const path = context.rng.pick([
      ".github/workflows/wp.yml",
      ".husky/pre-push",
      ".gitlab-ci.yml",
      ...context.files.commandFiles,
    ]);
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    const command = context.rng.pick([
      `node ${relativeSource(context, "")}`,
      `npx ${packageName(context)}`,
    ]);
    const content = path.endsWith(".yml")
      ? `jobs:\n  wp:\n    steps:\n      - run: ${command}\nwp:\n  script:\n    - ${command}\n`
      : `${command}\n`;
    return context.tree.write(path, content) ? `add ${path}: ${command}` : null;
  },
  "fallow-entry": (context) =>
    editFallowConfig(context, (config) => {
      config.entry = context.rng.pick([[relativeSource(context, "")], ["**/wp*.ts"], []]);
      return `entry = ${JSON.stringify(config.entry)}`;
    }),
  "fallow-ignore": (context) =>
    editFallowConfig(context, (config) => {
      const [key, value] = context.rng.pick([
        ["ignorePatterns", [relativeSource(context, "")]],
        ["ignorePatterns", ["**/*.test.*", "**/*.spec.*"]],
        ["ignoreDependencies", [packageName(context)]],
        ["ignoreExports", [{ exports: ["*"], file: relativeSource(context, "") }]],
      ]);
      config[key] = value;
      return `${key} = ${JSON.stringify(value)}`;
    }),
  "fallow-rule": (context) =>
    editFallowConfig(context, (config) => {
      const rule = context.rng.pick([
        "unused-file",
        "unused-export",
        "unused-dependency",
        "unresolved-import",
        "unlisted-dependency",
        "circular-dependency",
        "private-type-leak",
      ]);
      const severity = context.rng.pick(["off", "warn", "error"]);
      if (context.rng.chance(60)) config.rules = { ...config.rules, [rule]: severity };
      else
        config.overrides = [{ files: [relativeSource(context, "")], rules: { [rule]: severity } }];
      return `${rule}: ${severity}`;
    }),
  "fallow-option": (context) =>
    editFallowConfig(context, (config) => {
      const [key, value] = context.rng.pick([
        ["production", true],
        ["includeEntryExports", true],
        ["publicPackages", ["*"]],
        ["resolve", { conditions: ["source"] }],
        ["dynamicallyLoaded", [relativeSource(context, "")]],
        ["usedClassMembers", ["open"]],
        [
          "boundaries",
          {
            rules: [{ allow: [], from: "a" }],
            zones: [
              { name: "a", patterns: ["packages/**"] },
              { name: "b", patterns: ["**"] },
            ],
          },
        ],
      ]);
      config[key] = value;
      return key;
    }),
  "fallow-config-removed": (context) => {
    const path = context.files.fallowConfigs[0] ?? ".fallowrc.json";
    return context.tree.remove(path) ? path : null;
  },
  "ignore-file": (context) => {
    const near = pickPath(context, context.files.sources);
    if (!near) return null;
    const path = context.rng.pick([
      ".gitignore",
      inDir(parentOf(near), ".gitignore"),
      ".ignore",
      ".git/info/exclude",
      ...context.files.ignoreFiles,
    ]);
    const dir = path.startsWith(".git/") ? "" : parentOf(path);
    const pattern = context.rng.pick([
      posix.relative(dir || ".", near),
      basename(near),
      `*${extname(near)}`,
      "src/",
      `!${basename(near)}`,
      "lib",
    ]);
    const text = context.tree.read(path) ?? "";
    if (text && context.rng.chance(25))
      return context.tree.write(path, "") ? `empty ${path}` : null;
    return context.tree.write(path, `${text}\n${pattern}\n`) ? `${path}: ${pattern}` : null;
  },
  lockfile: (context) => {
    const path = context.files.lockfiles[0] ?? "package-lock.json";
    const text = context.tree.read(path);
    if (text !== null && context.rng.chance(30))
      return context.tree.remove(path) ? `remove ${path}` : null;
    return context.tree.write(path, text === null ? "{}\n" : `${text}\n`) ? path : null;
  },
  "workspace-file": (context) => {
    const path = "pnpm-workspace.yaml";
    const dir = context.rng.pick(context.files.packageDirs.filter(Boolean)) ?? "packages/*";
    const text = context.tree.read(path);
    return context.tree.write(
      path,
      context.rng.pick([
        `${text ?? ""}\n`,
        `packages:\n  - ${dir}\n`,
        `${text ?? "packages:\n  - packages/*\n"}overrides:\n  wp-missing: 1.0.0\n`,
        `packages:\n  - "**"\ncatalog:\n  wp-missing: 1.0.0\n`,
      ]),
    )
      ? path
      : null;
  },
  "install-package": (context) => {
    const name = context.rng.chance(40)
      ? (context.rng.pick(context.files.dependencyNames) ?? "wp-missing")
      : packageName(context);
    const path = `${installPath(context, name)}/package.json`;
    const manifest = {
      name,
      version: `1.0.${context.rng.below(3)}`,
      ...context.rng.pick([
        {},
        { bin: "cli.js" },
        { bin: { "wp-tool": "cli.js" } },
        { bin: { "run-tool": "cli.js" } },
        { exports: { ".": "./index.js" } },
        { peerDependencies: { react: "*", "wp-missing": "*" } },
        { types: "index.d.ts" },
      ]),
    };
    return writeJson(context.tree, path, manifest) ? `${path} ${JSON.stringify(manifest)}` : null;
  },
  "remove-package": (context) => {
    const path = context.rng.pick(context.files.installed);
    return path && context.tree.remove(path) ? path : null;
  },
  "edit-package": (context) => {
    const path = context.rng.pick(context.files.installed);
    const manifest = path && readJson(context.tree, `${path}/package.json`);
    if (!manifest) return null;
    const [key, value] = context.rng.pick([
      ["exports", { "./other": "./other.js" }],
      ["bin", { "wp-tool": "cli.js" }],
      ["bin", { "run-tool": "cli.js" }],
      ["exports", "./index.js"],
      ["peerDependencies", { "wp-missing": "*" }],
      ["bin", undefined],
    ]);
    manifest[key] = value;
    return writeJson(context.tree, `${path}/package.json`, manifest) ? `${path}: ${key}` : null;
  },
  "bin-entry": (context) => {
    const name = context.rng.pick(["wp-tool", "run-tool", "ci-tool", "vite"]);
    const path = inDir(
      context.rng.chance(70) ? "" : (context.focus ?? ""),
      `node_modules/.bin/${name}`,
    );
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    return context.tree.link(path, `../${packageName(context)}/cli.js`) ? `add ${path}` : null;
  },
  symlink: (context) => {
    const path = pickPath(context, [
      ...context.files.sources,
      ...context.files.manifests,
      ...context.files.tsconfigs,
    ]);
    if (!path) return null;
    const same = context.files.files.filter(
      (other) => extname(other) === extname(path) && other !== path,
    );
    const other = context.rng.pick(same);
    if (!other) return null;
    const target = posix.relative(parentOf(path) || ".", other);
    return context.tree.link(path, target) ? `${path} -> ${target}` : null;
  },
  "symlink-directory": (context) => {
    const path = pickPath(context, context.files.sources);
    const dir = path && parentOf(path);
    if (!dir) return null;
    const link = `${dir}-${context.rng.pick(NAMES)}`;
    return context.tree.link(link, basename(dir)) ? `${link} -> ${basename(dir)}` : null;
  },
  "linked-import": async (context) => {
    const path = pickPath(
      context,
      context.files.sources.filter((source) => parentOf(source)),
    );
    const dir = path && parentOf(path);
    const other = dir && sourceDir(context, dir);
    if (!other) return null;
    const link = `${dir}-wplink`;
    const ignored = context.rng.chance(30);
    const ready = ignored
      ? context.tree.write(".ignore", `${context.tree.read(".ignore") ?? ""}\n*-wplink\n`) &&
        context.tree.write(`${link}/${basename(path)}`, context.tree.read(path) ?? "")
      : context.tree.link(link, basename(dir));
    const importer = `${dir}/wp-linked.ts`;
    const line = `import "../${basename(link)}/${basename(path)}";\n`;
    if (!ready || !context.tree.write(importer, line)) return null;
    return changeLink(context, link, ignored && context.rng.chance(50) ? dir : other);
  },
  "linked-tsconfig-file": async (context) => {
    const { tree } = context;
    if (tree.exists("wp-src") || tree.exists("../tsconfig.json")) return null;
    const ready =
      writeJson(tree, "../tsconfig.json", {
        compilerOptions: { paths: { "@wp-linked/*": [`./${tree.name}/wp-shared/*`] } },
      }) &&
      writeJson(tree, "tsconfig.json", { files: ["./wp-linked/index.ts"] }) &&
      tree.write("wp-src/index.ts", 'import "@wp-linked/a";\n') &&
      tree.write("wp-shared/a.ts", "export {};\n") &&
      tree.write("wp-other/a.ts", "export {};\n") &&
      tree.link("wp-linked", "wp-src");
    return ready ? changeLink(context, "wp-linked", "wp-other") : null;
  },
  "linked-package": async (context) => {
    const { files, rng, tree } = context;
    const dirs = files.packageDirs.filter(Boolean);
    const dir = rng.pick(dirs);
    const user = rng.pick(dirs.filter((other) => other !== dir));
    const name = dir && readJson(tree, `${dir}/package.json`)?.name;
    const manifest = user && readJson(tree, `${user}/package.json`);
    if (!manifest || typeof name !== "string") return null;
    const main = "wp-linked.ts";
    const link = `node_modules/${name}`;
    const ready =
      writeJson(tree, `${user}/package.json`, {
        ...manifest,
        dependencies: { ...manifest.dependencies, [name]: "*" },
        main,
      }) &&
      tree.write(`${user}/${main}`, `import "${name}";\n`) &&
      tree.link(link, posix.relative(parentOf(link), dir));
    return ready ? changeLink(context, link, user) : null;
  },
  mode: (context) => {
    const path = pickPath(context, [
      ...context.files.sources,
      ...context.files.sources,
      ...context.files.manifests,
      ...context.files.configs,
    ]);
    const mode = context.rng.pick([0o000, 0o200, 0o400, 0o600, 0o755]);
    return path && context.tree.chmod(path, mode) ? `${path} ${mode.toString(8)}` : null;
  },
  "git-branch": (context) =>
    context.tree.checkout("warm-parity-other") ? "warm-parity-other" : null,
  "above-root": (context) => {
    const name = context.rng.pick([
      "tsconfig.json",
      "package.json",
      "package-lock.json",
      "node_modules/wp-missing/package.json",
      ".gitignore",
      ".fallowrc.json",
    ]);
    const contents = {
      ".fallowrc.json": '{ "rules": { "unused-file": "off" } }\n',
      ".gitignore": "src\n",
      "node_modules/wp-missing/package.json":
        '{ "name": "wp-missing", "bin": { "wp-tool": "cli.js" } }\n',
      "package-lock.json": "{}\n",
      "package.json":
        '{ "name": "above", "dependencies": { "wp-missing": "1" }, "imports": { "#wp": "./x.js" } }\n',
      "tsconfig.json":
        '{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./project/*"] } } }\n',
    };
    const path = `../${name}`;
    if (context.tree.exists(path)) return context.tree.remove(path) ? `remove ${path}` : null;
    return context.tree.write(path, contents[name]) ? `add ${path}` : null;
  },
  relocate: (context) =>
    context.tree.relocate(context.tree.name === "project" ? "relocated" : "project")
      ? context.tree.name
      : null,
  "working-directory": (context) => {
    context.run.cwd = context.rng.pick(["root", "below", "above"]);
    return context.run.cwd;
  },
  environment: (context) => {
    const [name, value] = context.rng.pick([
      ["FALLOW_PRODUCTION", "true"],
      ["FALLOW_PRODUCTION_DEAD_CODE", "true"],
      ["FALLOW_PRODUCTION_HEALTH", "true"],
      ["FALLOW_MAX_FILE_SIZE", "0.0001"],
      ["FALLOW_MAX_FILE_SIZE", "1"],
      ["FALLOW_CACHE_MAX_SIZE", "1"],
      ["FALLOW_SUGGESTIONS", "off"],
      ["FALLOW_PACKAGE_BASELINES", "0"],
      ["FALLOW_CHANGED_SINCE", "HEAD"],
      ["NODE_ENV", "production"],
    ]);
    if (context.run.env[name] === value) delete context.run.env[name];
    else context.run.env[name] = value;
    return `${name}=${context.run.env[name] ?? "(unset)"}`;
  },
  flags: (context) =>
    toggleFlag(
      context,
      context.rng.pick([
        ["--production"],
        ["--changed-since", "HEAD"],
        ["--max-file-size", "1"],
        ["--threads", "1"],
        ["--workspace", "*"],
      ]),
    ),
  "other-command": async (context) => {
    const args = context.rng.pick([
      ["dead-code"],
      [],
      ["dead-code", "--production"],
      ["--production"],
      ["health"],
      ["duplication"],
      ["security"],
      ["dead-code", "--workspace", "*"],
      ["architecture"],
      ["project", "info"],
    ]);
    await context.warm(args);
    return args.join(" ") || "(bare)";
  },
  "other-binary": async (context) => {
    if (!context.otherBinary) return null;
    await context.warm(undefined, context.otherBinary);
    return "run the other binary";
  },
  "damage-cache": (context) => context.damageCache(),
  "old-cache": (context) => context.restoreOldCache(),
  parallel: (context) => {
    context.run.parallel = true;
    return "two runs at once";
  },
  settle: async (context) => {
    await context.settle();
    await context.warm();
    return "wait for settled timestamps";
  },
};

/** Mutations that a random sequence picks more often than the others. */
const FREQUENT = [
  "settle",
  "settle",
  "settle",
  "edit-imports",
  "edit-exports",
  "add-source",
  "delete-source",
  "manifest-scripts",
  "manifest-entry",
  "manifest-dependency",
  "tsconfig-paths",
  "tsconfig-link",
  "plugin-config-presence",
  "plugin-config-literal",
  "ignore-file",
  "install-package",
];

export const MUTATION_NAMES = Object.keys(MUTATIONS);
export const MUTATION_POOL = [...MUTATION_NAMES, ...FREQUENT];

/** The branch that `git-branch` checks out: many files differ from the start. */
export const writeOtherBranch = (tree, files, rng) => {
  const context = { files, focus: undefined, rng, run: {}, tree };
  for (const name of [
    "edit-exports",
    "edit-imports",
    "delete-source",
    "rename-source",
    "add-source",
    "manifest-dependency",
    "manifest-scripts",
    "tsconfig-paths",
    "plugin-config-literal",
  ])
    for (let index = 0; index < 6; index += 1) MUTATIONS[name](context);
};
