//! Shared fixed-window duration normalization and reset rounding.
use std::time::Duration;

pub const MIN_FIXED_WINDOW: Duration = Duration::from_secs(1);
pub const MAX_FIXED_WINDOW: Duration = Duration::from_secs(365 * 24 * 60 * 60);

pub fn normalize_fixed_window(window: Duration) -> Duration {
    let bounded = window.clamp(MIN_FIXED_WINDOW, MAX_FIXED_WINDOW);
    // Millisecond expiry, rounded up once for both storage implementations.
    let millis =
        bounded.as_millis() + u128::from(!bounded.subsec_nanos().is_multiple_of(1_000_000));
    Duration::from_millis(millis as u64)
}

pub fn fixed_window_millis(window: Duration) -> i64 {
    window.as_millis().clamp(1, i64::MAX as u128) as i64
}

pub fn fixed_window_reset_seconds(remaining: Duration) -> u64 {
    remaining
        .as_secs()
        .saturating_add(u64::from(remaining.subsec_nanos() > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_duration_rounds_once_and_keeps_the_original_bounds() {
        assert_eq!(normalize_fixed_window(Duration::ZERO), MIN_FIXED_WINDOW);
        assert_eq!(
            normalize_fixed_window(MAX_FIXED_WINDOW + Duration::from_secs(1)),
            MAX_FIXED_WINDOW
        );
        assert_eq!(
            normalize_fixed_window(Duration::from_secs(1) + Duration::from_nanos(1)),
            Duration::from_millis(1001)
        );
        assert_eq!(fixed_window_millis(Duration::ZERO), 1);
        assert_eq!(fixed_window_reset_seconds(Duration::ZERO), 0);
        assert_eq!(fixed_window_reset_seconds(Duration::from_nanos(1)), 1);
        assert_eq!(
            fixed_window_reset_seconds(Duration::from_secs(1) + Duration::from_nanos(1)),
            2
        );
    }
}
