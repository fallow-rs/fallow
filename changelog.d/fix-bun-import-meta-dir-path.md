### Fixed

- **Bun `import.meta.dir` and `import.meta.path` module-relative path tracking.** Recognize Bun's `import.meta.dir` everywhere `import.meta.dirname` is accepted (module-dir path joins, Alchemy stack configs, plugin config path anchors, and trusted-path analysis), and recognize `import.meta.path` alongside `import.meta.filename` for `path.dirname(...)`, `createRequire(...)`, and trusted-path checks so files referenced through Bun module-relative paths are credited instead of reported as unused.
