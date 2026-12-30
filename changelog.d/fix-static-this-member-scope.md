### Fixed

- **Static `this` no longer credits the type of a same-named instance member on the same class.** `this.member` accesses inside static methods, getters, setters, field initializers, accessors, and static blocks now use a separate static scope key instead of resolving against same-class instance field or parameter-property bindings, so unused members on the instance member's type are reported. The extraction cache version is bumped so warm scans pick up the updated member reads. (Closes [#7995](https://github.com/fallow-rs/fallow/issues/7995))
