### Added

- Add the opt-in `unused-frozen-object-member` rule (off by default) to report unread static keys of internal `Object.freeze({ ... })` literal maps. Enable it in `rules`, in a file override, or with `--only-rules unused-frozen-object-member`. No automatic fix is available because initializer expressions can have side effects. A finding on a run with an incomplete import graph carries `reachability_caveats[]`. Twelve arrays carry it: `unused_frozen_object_members[]` joins the eleven arrays that carried it before. (#7910)
