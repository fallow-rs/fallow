### Fixed

- **Count Vitest-only call matchers in `low-signal-tests` (`mock-call-mirror`)**: `is_mock_call_matcher` now recognizes `toHaveBeenCalledOnce`, `toHaveBeenCalledExactlyOnceWith`, `toHaveBeenCalledBefore`, and `toHaveBeenCalledAfter` alongside the standard Jest/Vitest call matchers. (Closes [#6382](https://github.com/fallow-rs/fallow/issues/6382))
