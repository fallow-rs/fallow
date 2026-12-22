# Fallow for Neovim

Neovim configuration for [`fallow-lsp`](https://github.com/fallow-rs/fallow), the language server behind Fallow's editor diagnostics.

## What works

- diagnostics for unused files, exports, types, dependencies, enum/class members, unresolved imports, unlisted deps, duplicate exports, circular dependencies, and duplication
- hover information
- quick-fix code actions
- code lens where Neovim surfaces them, as text without a click action

This setup launches `fallow-lsp` to run analysis.

## Installation

Install Fallow globally so `fallow-lsp` is available on your `PATH`:

```sh
npm install -g fallow
```

Confirm Neovim can see the language server binary:

```sh
fallow-lsp --version
```

## Configuration

Add the language server to your Neovim config:

```lua
vim.lsp.config("fallow", {
	cmd = { "fallow-lsp" },
	filetypes = {
		"javascript",
		"javascriptreact",
		"typescript",
		"typescriptreact",
		"vue",
		"svelte",
		"astro",
		"mdx",
		"json",
	},
	root_markers = {
		".fallowrc.json",
		".fallowrc.jsonc",
		"fallow.toml",
		".fallow.toml",
		"package.json",
		".git",
	},
	init_options = {
		-- Hide the findings of a rule in the editor. A rule that you
		-- do not list stays visible.
		rules = {
			["circular-dependency"] = false,
		},
	},
})

vim.lsp.enable("fallow")
```

`init_options` is optional; `cmd`, `filetypes`, and `root_markers` alone are enough to attach. The `rules` table filters editor diagnostics and does not change your project config:

- `false` hides the findings of a rule.
- `true` does not turn on a rule that the project config leaves off, such as an opt-in rule. Set the severity of that rule in the `rules` section of the project config, for example `"rules": { "prop-drilling": "warn" }`.

The keys are the rule names of the Fallow config (kebab-case). A client can fetch the live catalog with the custom `fallow/rules` request.

The server reads `init_options` once, when it starts. After you change them, restart Neovim, or stop the client with `:lua vim.lsp.stop_client(vim.lsp.get_clients({ name = "fallow" }))` and open the file again with `:edit`. The server picks up a change to the project config without a restart.

If `:set filetype?` does not show `mdx` for an `.mdx` file, register the file type:

```lua
vim.filetype.add({ extension = { mdx = "mdx" } })
```

Fallow refreshes diagnostics on save. When the client supports `workspace.diagnostics.refreshSupport`, it can pull diagnostics (LSP 3.17) and the server asks it to pull again after each analysis. For a client without that capability, the server pushes the diagnostics instead. You do not need to configure this. The first analysis runs when the server attaches, so a freshly opened buffer shows findings once the initial pass completes (or after the next save), not necessarily the instant the file opens.

## Binary resolution

Neovim runs the `cmd` exactly as configured. If `fallow-lsp` is not on Neovim's `PATH`, point `cmd` at the absolute binary path:

```lua
vim.lsp.config("fallow", {
	cmd = { "/absolute/path/to/fallow-lsp" },
	filetypes = {
		"javascript",
		"javascriptreact",
		"typescript",
		"typescriptreact",
		"vue",
		"svelte",
		"astro",
		"mdx",
		"json",
	},
	root_markers = {
		".fallowrc.json",
		".fallowrc.jsonc",
		"fallow.toml",
		".fallow.toml",
		"package.json",
		".git",
	},
})
```

## Development

1. Install Fallow globally with `npm install -g fallow`.
2. Add the config above to your Neovim setup.
3. Open a TypeScript or JavaScript project and run `:checkhealth vim.lsp`.
4. Confirm `fallow` is attached with `:lua vim.print(vim.lsp.get_clients({ name = "fallow" }))`.
