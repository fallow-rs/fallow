### Fixed

- **Read class getters and non-enumerable properties in Node API options.**
  `@fallow-cli/fallow-node` now reads own and inherited getters and
  non-function properties from class instances and plain objects. It ignores
  methods and setter-only properties. Unreadable objects such as `Date`,
  `Promise`, or empty class instances now reject with `FALLOW_INVALID_INPUT`
  instead of analyzing the current directory.
