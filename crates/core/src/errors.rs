/// Error code for a configuration error.
const CONFIG_ERROR_CODE: &str = "E004";

/// Errors that can occur during analysis.
///
/// Analysis reports only configuration errors through this type. The
/// `Display` output is `error[E004]: Configuration error: <message>`.
#[derive(Debug)]
pub struct FallowError {
    /// The configuration error message.
    message: String,
}

impl FallowError {
    /// Create a config error with the `E004` error code.
    pub fn config(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for FallowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "error[{CONFIG_ERROR_CODE}]: Configuration error: {}",
            self.message
        )
    }
}

impl std::error::Error for FallowError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_error_display_is_stable() {
        let err = FallowError::config("invalid TOML");
        assert_eq!(
            err.to_string(),
            "error[E004]: Configuration error: invalid TOML"
        );
    }
}
