#[cfg(test)]
use fallow_engine::programmatic::gates::count_to_i64;
pub use fallow_engine::programmatic::gates::signed_delta;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_is_signed() {
        assert_eq!(signed_delta(7, 3), 4);
        assert_eq!(signed_delta(3, 7), -4);
        assert_eq!(signed_delta(5, 5), 0);
    }

    #[test]
    fn delta_saturates_instead_of_wrapping() {
        assert_eq!(signed_delta(usize::MAX, 0), i64::MAX);
        assert_eq!(signed_delta(0, usize::MAX), i64::MIN);
    }

    #[test]
    fn count_saturates_instead_of_wrapping() {
        assert_eq!(count_to_i64(42), 42);
        assert_eq!(count_to_i64(usize::MAX), i64::MAX);
    }
}
