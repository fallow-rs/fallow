//! Checks of the option values that every surface reads: the CLI, the MCP
//! server and the Node bindings. A surface adds the spelling of its own
//! option in front of the message.

use crate::programmatic::gates::tolerance::Tolerance;

/// Check a regression `tolerance`, also when no gate reads it.
///
/// A blank or absent value means zero.
///
/// # Errors
///
/// Returns the reason for a value that is not a count or a percentage.
pub fn validate_tolerance(tolerance: Option<&str>) -> Result<Tolerance, String> {
    let text = tolerance.unwrap_or_default();
    match Tolerance::parse(text)? {
        Tolerance::Percentage(percent) if !percent.is_finite() => Err(format!(
            "tolerance percentage must be a finite number: {text}"
        )),
        tolerance => Ok(tolerance),
    }
}

/// Check a CRAP score threshold. `-0.0` becomes `0.0`, which turns the CRAP
/// findings off.
///
/// # Errors
///
/// Returns the reason for a value that is negative or not finite. A NaN or
/// infinite threshold would hide every CRAP finding, and a negative one would
/// report every function.
pub fn validate_max_crap(max_crap: f64) -> Result<f64, String> {
    if !max_crap.is_finite() || max_crap < 0.0 {
        return Err(format!(
            "must be a finite number of 0 or more (got {max_crap})"
        ));
    }
    Ok(if max_crap == 0.0 { 0.0 } else { max_crap })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crap_threshold_is_finite_and_not_negative() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, -0.001] {
            let error = validate_max_crap(bad).expect_err("must be refused");
            assert!(error.contains("finite number of 0 or more"), "{error}");
        }
        for good in [0.0, 0.5, 30.0, 10_000.0] {
            assert_eq!(validate_max_crap(good), Ok(good));
        }
        assert!(
            validate_max_crap(-0.0).is_ok_and(f64::is_sign_positive),
            "the sign of a zero must not reach a report"
        );
    }

    #[test]
    fn a_tolerance_is_a_count_or_a_percentage() {
        for bad in ["zz-bogus", "-1", "-2%", "2.5", "NaN%", "inf%"] {
            assert!(validate_tolerance(Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(validate_tolerance(None), Ok(Tolerance::Absolute(0)));
        assert_eq!(validate_tolerance(Some("")), Ok(Tolerance::Absolute(0)));
        assert_eq!(validate_tolerance(Some("5")), Ok(Tolerance::Absolute(5)));
        assert_eq!(
            validate_tolerance(Some("2%")),
            Ok(Tolerance::Percentage(2.0))
        );
    }
}
