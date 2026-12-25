//! The mode of the mutant type check (`fallow mutation --typecheck`), shared
//! by the config, the run options and the report.

use serde::{Deserialize, Serialize};

/// Which mutants `fallow mutation` type-checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TypecheckMode {
    /// No type check.
    #[default]
    Off,
    /// The survivors, after their tests.
    Survivors,
    /// Each covered mutant, before its tests. A mutant that does not
    /// type-check runs no test.
    All,
}

impl TypecheckMode {
    /// True when the run type-checks mutants.
    #[must_use]
    pub const fn is_on(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// The accepted values of a [`setting`], for an error message.
pub const SETTING_VALUES: &str = "true, false, \"survivors\" or \"all\"";

/// The boolean-or-string form of a [`TypecheckMode`]: `false` is off, `true`
/// and `"survivors"` check the survivors, and `"all"` checks each covered
/// mutant. A reader or a writer that knows only the boolean form stays
/// compatible, because `Off` and `Survivors` are written as booleans.
pub mod setting {
    use std::fmt;

    use serde::de::{Error, Visitor};
    use serde::{Deserializer, Serializer};

    use super::{SETTING_VALUES, TypecheckMode};

    /// Writes `mode` as a boolean, or as `"all"`.
    ///
    /// # Errors
    ///
    /// Returns the error of the serializer.
    pub fn serialize<S: Serializer>(
        mode: &TypecheckMode,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match mode {
            TypecheckMode::Off => serializer.serialize_bool(false),
            TypecheckMode::Survivors => serializer.serialize_bool(true),
            TypecheckMode::All => serializer.serialize_str("all"),
        }
    }

    /// Reads a boolean, `"survivors"` or `"all"`.
    ///
    /// # Errors
    ///
    /// Returns an error that lists the accepted values for each other value.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<TypecheckMode, D::Error> {
        struct Setting;

        impl Visitor<'_> for Setting {
            type Value = TypecheckMode;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(SETTING_VALUES)
            }

            fn visit_bool<E: Error>(self, on: bool) -> Result<TypecheckMode, E> {
                Ok(if on {
                    TypecheckMode::Survivors
                } else {
                    TypecheckMode::Off
                })
            }

            fn visit_str<E: Error>(self, name: &str) -> Result<TypecheckMode, E> {
                match name {
                    "survivors" => Ok(TypecheckMode::Survivors),
                    "all" => Ok(TypecheckMode::All),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(name), &self)),
                }
            }
        }

        deserializer.deserialize_any(Setting)
    }
}
