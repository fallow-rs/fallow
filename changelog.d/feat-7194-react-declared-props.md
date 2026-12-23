### Added

- **`unused-component-prop` reports React props that a component declares and never takes.** The rule now reports a member of a same-file props type that no component of the type destructures or reads. Examples are `isLast` in `({ label }: Props)` and in `(props: { label: string; isLast: boolean }) => props.label`. Components that are exported where they are declared stay excluded. A props type that such a component shares with a local component is also excluded. The rule abstains when another file can read the prop: a parent reads it from the element (`child.props.value`), or the file has a sibling for another platform (`Card.android.tsx`). (Refs [#7194](https://github.com/fallow-rs/fallow/issues/7194))

### Changed

- **`unused-component-prop` abstains when the file uses a React props type in another way.** For `(props: Props)`, the rule no longer reports a member of an exported type, a member that another component of the type reads, or a member that only guides the caller (`onExport?: never`). It also skips `key`, `ref`, a `_props` parameter without a reference, and a component that is passed as a value. A finding that the rule no longer reports can leave a stale suppression comment. The extraction cache version changes, so the first run parses all files again. (Refs [#7194](https://github.com/fallow-rs/fallow/issues/7194))

### Fixed

- **`unused-component-prop` counts a React prop that a parameter default reads.** In `({ a, b = a }) => b`, the rule reported `a`. (Refs [#7194](https://github.com/fallow-rs/fallow/issues/7194))
- **`unused-component-prop` abstains on a computed key in a props destructure.** `const { [key]: value } = props` can read any prop, but the rule reported the props that no static key names. (Refs [#7194](https://github.com/fallow-rs/fallow/issues/7194))
- **`unused-component-prop` finds a `memo` comparator around a nested wrapper.** In `memo(memo(Card), areEqual)` and `memo(forwardRef(Card), areEqual)`, the comparator can read any prop, but the rule reported props of `Card`. (Refs [#7194](https://github.com/fallow-rs/fallow/issues/7194))
