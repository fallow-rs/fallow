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
  - an `expect().resolves` or `expect().rejects` assertion without `await` in a
    file that imports from `vitest`, because Vitest awaits it or fails the test.
