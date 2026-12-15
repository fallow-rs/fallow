//! Small sets of independent options and facts.

/// Define a set of up to 32 flags, or construct a set from named conditions.
/// Each constant selects one bit in declaration order. In a constructor,
/// omitted flags are off. For example, `flag_set!(Options { QUIET: quiet })`
/// sets only the `QUIET` flag when `quiet` is true.
#[macro_export]
macro_rules! flag_set {
    ($(#[$meta:meta])* $vis:vis struct $name:ident { $($(#[$fmeta:meta])* $flag:ident,)* }) => {
        const _: () = {
            let names: &[&str] = &[$(stringify!($flag)),*];
            assert!(names.len() <= 32, "flag_set! supports at most 32 flags");
        };

        $(#[$meta])*
        #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
        $vis struct $name(u32);

        impl $name {
            $crate::flag_set!(@bits 0u32; $($(#[$fmeta])* $flag,)*);

            /// Create an empty set.
            #[must_use]
            pub const fn empty() -> Self {
                Self(0)
            }

            /// Check whether all the selected flags are present.
            #[must_use]
            pub const fn contains(self, flags: Self) -> bool {
                self.0 & flags.0 == flags.0
            }

            /// Add the selected flags.
            #[must_use]
            pub const fn with(self, flags: Self) -> Self {
                Self(self.0 | flags.0)
            }

            /// Add flags to this set.
            pub const fn insert(&mut self, flags: Self) {
                *self = self.with(flags);
            }

            /// Remove the selected flags.
            #[must_use]
            pub const fn without(self, flags: Self) -> Self {
                Self(self.0 & !flags.0)
            }

            /// Set or clear the selected flags.
            #[must_use]
            pub const fn with_value(self, flags: Self, enabled: bool) -> Self {
                if enabled { self.with(flags) } else { self.without(flags) }
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                let mut set = f.debug_set();
                $(if self.contains(Self::$flag) {
                    set.entry(&format_args!("{}", stringify!($flag)));
                })*
                set.finish()
            }
        }
    };
    ($($name:ident)::+ { $($flag:ident: $value:expr),* $(,)? }) => {{
        type __FlagSet = $($name)::+;
        __FlagSet::empty()$(.with_value(__FlagSet::$flag, $value))*
    }};
    (@bits $bit:expr; ) => {};
    (@bits $bit:expr; $(#[$meta:meta])* $flag:ident, $($rest:tt)*) => {
        $(#[$meta])*
        pub const $flag: Self = Self(1u32 << $bit);
        $crate::flag_set!(@bits ($bit + 1); $($rest)*);
    };
}
