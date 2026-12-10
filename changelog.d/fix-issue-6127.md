### Fixed

- Confirm unsettled first-pass mutation timeouts whose doubled-timeout retry survives with a follow-up confirmation pass instead of marking them `flaky` immediately, so confirmed survivors stay visible and cacheable (#6127).
- Confirm non-assertion `error` kills under recent host load, recent timeouts, or slow runs with a control check on the failing test and a repeat run under the mutant, while keeping the assertion kill path unchanged (#6127).
