# Fallow for JetBrains IDEs

Setup of [`fallow-lsp`](https://github.com/fallow-rs/fallow), the language server behind Fallow's editor diagnostics, in WebStorm, IntelliJ IDEA, and PhpStorm.

The setup uses [LSP4IJ](https://plugins.jetbrains.com/plugin/23257-lsp4ij), a free plugin from Red Hat that connects a JetBrains IDE to a language server. Fallow has no JetBrains plugin of its own. The steps are the same in the three IDEs.

## What works

- diagnostics for unused files, exports, types, dependencies, enum/class members, unresolved imports, unlisted deps, duplicate exports, circular dependencies, and duplication
- hover information, for example the files that import an export
- quick-fix code actions, for example `Remove unused export` and `Delete this unused file`
- code lenses, for example `imported by 3 files` above an export

`fallow-lsp` does not supply inlay hints, completion, or formatting. The IDE continues to supply these features.

## Requirements

- WebStorm, IntelliJ IDEA, or PhpStorm 2025.3 or later. LSP4IJ 0.31.0 does not support earlier versions. For an earlier IDE, use a version from the [LSP4IJ version list](https://plugins.jetbrains.com/plugin/23257-lsp4ij/versions).
- Fallow 4.0 or later. The npm package needs Node.js 22 or later.

## Installation

1. Install Fallow globally so that `fallow-lsp` is on your `PATH`:

   ```sh
   npm install -g fallow
   ```

2. Make sure that the language server starts:

   ```sh
   fallow-lsp --version
   ```

3. In the IDE, open **Settings | Plugins | Marketplace**.
4. Search for `LSP4IJ` and select **Install**. Restart the IDE if it asks you to.

## Configuration

### Add the language server

1. Open **Settings | Languages & Frameworks | Language Servers (LSP4IJ)**.
2. Select **+** to open the **New Language Server** dialog.
3. In the **Server** tab, set **Name** to `Fallow`.
4. Set **Command** to the command for your system:

   | System | Command |
   | --- | --- |
   | macOS, Linux | `fallow-lsp` |
   | Windows | `fallow-lsp.cmd` |

   The command needs no arguments. Keep **Transport** on **Standard input and output (stdio)** and keep **Working Directory** empty.

5. Do the steps in [Map the files](#map-the-files). Then select **OK**.

### Map the files

Open the **Mappings** tab, then **File name patterns**. Add one row for each line of this table. Use a semicolon between patterns.

| File name patterns | Language Id |
| --- | --- |
| `*.js;*.mjs;*.cjs` | `javascript` |
| `*.jsx` | `javascriptreact` |
| `*.ts;*.mts;*.cts` | `typescript` |
| `*.tsx` | `typescriptreact` |
| `*.vue` | `vue` |
| `*.svelte` | `svelte` |
| `*.astro` | `astro` |
| `*.css` | `css` |
| `*.scss` | `scss` |
| `*.sass` | `sass` |
| `*.less` | `less` |
| `package.json` | `json` |

The `package.json` row shows dependency findings, such as `unused-dependency`, in that file. Fallow also analyzes `*.gts`, `*.gjs`, `*.mdx`, `*.html`, `*.graphql`, and `*.gql` files. Add a row for each of these types that your project uses.

Use file name patterns, not the **Language** and **File type** lists. The available languages and file types are different in each IDE. The patterns are the same in all of them. Fallow finds the type of a file from its extension and does not read the language ID.

The mappings only select the files that show Fallow results in the editor. The analysis always includes the full project.

### Use the Fallow version of the project

A global installation can differ from the version that your project uses. To start the project version, set **Command** to the binary in `node_modules`:

| System | Command |
| --- | --- |
| macOS, Linux | `"$PROJECT_DIR$/node_modules/.bin/fallow-lsp"` |
| Windows | `"$PROJECT_DIR$/node_modules/.bin/fallow-lsp.cmd"` |

LSP4IJ replaces `$PROJECT_DIR$` with the project folder. This command applies to all your projects, so each project must have `fallow` in its dependencies.

### Set options

Options are not necessary. To set them, open the **Configuration** tab, then **Server**, and write JSON in **Initialization Options**. Do not use the **Configuration** field, because Fallow does not read settings from it.

Every rule that your project config enables shows in the editor. This example hides one rule in the editor and does not change the project config:

```json
{
  "rules": {
    "circular-dependency": false
  }
}
```

| Option | Effect |
| --- | --- |
| `rules` | Set a rule name to `false` to hide its diagnostics. |
| `mutedCategories` | A list of diagnostic codes to hide, for example `["code-duplication"]`. |
| `requireConfigFile` | Set to `true` to show diagnostics only in projects that have a Fallow config file. |
| `configPath` | The path to the Fallow config file. |
| `changedSince` | A git ref. Fallow shows diagnostics only for files that changed after this ref. |
| `production` | Set to `true` to use production mode. |
| `health` | Set to `{ "inlineComplexity": true }` to add a code lens above each function that is more complex than the thresholds. |

Fallow reads these options only when it starts. After a change, restart the server in the **Language Servers** tool window.

## Workspace root

LSP4IJ sends the content roots of the IDE project to the server as workspace folders. Fallow analyzes one root for each server process and uses the first folder in that list.

- Open the folder that contains the root `package.json`. For a monorepo, open the root of the monorepo. Fallow finds the workspace packages from there.
- For a project with one root, keep the **Workspace Folders** tab empty.
- Do not set `lazy` or top-level `markers` in that tab. Both settings send the folders after the start, and Fallow does not follow those changes.

If one IDE window contains independent projects, start one server for each project. Put this JSON in the **Workspace Folders** tab:

```json
{
  "serverInstances": {
    "markers": [".fallowrc.json"]
  }
}
```

LSP4IJ then uses the nearest parent folder that has a `.fallowrc.json` file as the root. Use the name of a file that is only in the root of each project. Do not use `package.json` in a monorepo, because each package would get its own server and its own incomplete analysis.

## Use

Open a JavaScript or TypeScript file. The first analysis starts when you open the first mapped file. Diagnostics show when that analysis is complete.

- **Diagnostics:** Fallow analyzes the files on disk. Save a file to update its results. While a file has unsaved changes, its diagnostics, hover text, and code lenses can be absent.
- **Code actions:** Put the caret on a diagnostic and press **Alt+Enter** (**Option+Enter** on macOS).
- **Hover:** Point to the name of an export.
- **Code lenses:** The lenses are text only. With `fallow-lsp` 4.0.0, a click on a lens shows a command error, because LSP4IJ has no handler for the `fallow.showReferences` and `fallow.noop` commands. Later versions send these commands only to a client that supports them. Use hover to see the files that import an export. To change the position of the lenses or to hide them, open **Settings | Editor | Inlay Hints** and find **LSP CodeLens**.

For the full Health and Security reports, run `npx fallow health` and `npx fallow security` in the terminal of the IDE.

## Troubleshooting

Open the **Language Servers** tool window first. It shows the state of the `Fallow` server and its log. To see the protocol messages, set the trace level of the server to `verbose`.

| Problem | Solution |
| --- | --- |
| The server does not start. | Run `fallow-lsp --version` in a terminal. If the command operates there but not in the IDE, the IDE has a different `PATH`. Restart the IDE, or set **Command** to the absolute path of `fallow-lsp`. Put a path that contains spaces in double quotes. |
| The server does not start on Windows. | Use `fallow-lsp.cmd`, not `fallow-lsp`. |
| The start fails with a message about `issueTypes`. | Replace `issueTypes` with `rules` in **Initialization Options**. |
| The server does not start when you open a file. | Make sure that a pattern in the **Mappings** tab matches the file name. |
| The server runs, but shows no diagnostics. | Wait for the log message `Analysis complete`, then save the file. If `requireConfigFile` is `true`, make sure that the project has a config file. |
| The results are for the wrong folder. | Find the `workspaceFolders` value of the `initialize` request in the protocol messages. The first folder must be the project root. See [Workspace root](#workspace-root). |
| Many dependency or import findings are not correct. | Install the project dependencies so that `node_modules` exists. |
| Each result shows two times. | In IntelliJ IDEA 2026.3 or later, make sure that Fallow is not also in **Settings \| Languages & Frameworks \| Language Servers**, the IDE's own list. |
| The editor and the CLI show different results. | Compare `fallow-lsp --version` with `npx fallow --version`. Then see [Use the Fallow version of the project](#use-the-fallow-version-of-the-project). |
