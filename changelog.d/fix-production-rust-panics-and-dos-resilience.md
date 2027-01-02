### Fixed

- **Empty JSDoc `typeof import("")` expressions no longer panic during extraction.** The extractor skips empty import specifiers in JSDoc block comments.
- **Malformed named regex groups and large alternations no longer panic or stall ReDoS analysis.** The regex classifier bounds named-group header scans to the group close and checks alternation prefixes in `O(B log B)` time.
- **Deep or cyclic namespace re-export paths no longer trigger exponential work or stack overflow.** Namespace path traversal runs iteratively, ignores duplicate edges, and stops after 64 hops by treating the remaining modules as used.
- **Glimmer template scanning no longer overflows the stack on repeated `=` characters or deep sub-expressions.** Named-argument prefix stripping runs iteratively and caps parenthesized sub-expression nesting at 32 levels.
- **Brace expansion in plugin checks and migration config matching stays bounded.** Patterns with more than 8 brace groups or 256 concrete expansions return the literal pattern.
- **The LSP server handles non-UTF-8 command-line arguments without panicking.** Version flag inspection reads raw OS arguments via `std::env::args_os()`.
- **Export-list fix planning stays fast on files with thousands of trailing comment or blank lines.** Statement parsing skips blank and line-comment runs without repeated re-parsing and refuses to rewrite when a clause follows past the line limit.
- **Wall-time instrumentation preserves `using` disposal tracking across `switch` case fallthrough.** Synchronous promise-return rewriting keeps resource scope depth across cases within one `switch` block.

### Security

- **Config `extends` checks in `fallow setup agent` enforce the project read scope.** Unreadable-source inspection uses `read_guard` inside the project scope base so parent paths outside the repository fail closed.
