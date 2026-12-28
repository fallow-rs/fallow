### Fixed

- **`low-signal-test` reports fewer tests that are not weak.** The rule no
  longer reports these tests:
  - a Chai `should` assertion inside `expect()`, such as
    `expect(value.should.be.eql(1))`;
  - a test in a Playwright suite or file that a bare `test.skip()` or
    `test.fixme()` skips;
  - a call without a title of a `test` function that the file declares;
  - an empty test that is the only content of an `if` or `else` branch, such as
    `if (isDev) { it("is skipped", () => {}); return }`;
  - an async `expect` assertion without `await` (`resolves`, `rejects`, `poll`
    or `element`) in the body of a Vitest test. Vitest 4 awaits it or fails the
    test, and Vitest 5 fails the test. The file must import a value from
    `vitest`, and no other module can give it its `expect`.
