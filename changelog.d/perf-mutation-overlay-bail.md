### Performance

- Whole-file overlay authored mutant runs now adopt the baseline test index and run covering tests fastest first with `bail: true` on runners with the `adopt` capability (Vitest), stopping at the first failed test instead of running every covering test file.
