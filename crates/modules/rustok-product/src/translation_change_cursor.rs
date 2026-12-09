use rustok_api::PortError;
use rustok_translation_targets::OpaqueCursor;

/// Encode a high-water/continuation pair for a Product translation journal.
/// A target with a versioned outer cursor wraps this pair after encoding.
pub(crate) fn encode(
    through: u64,
    after: u64,
    error_code: &'static str,
    bounds_message: &'static str,
) -> Result<OpaqueCursor, PortError> {
    if through == 0 || after == 0 || after > through {
        return Err(PortError::invariant_violation(error_code, bounds_message));
    }

    OpaqueCursor::new(format!("{through}:{after}"))
        .map_err(|error| PortError::invariant_violation(error_code, error.to_string()))
}

/// Decode a canonical positive-decimal high-water/continuation pair.
/// A target with a versioned outer cursor strips its own prefix before calling this parser.
pub(crate) fn decode(
    cursor: &OpaqueCursor,
    error_code: &'static str,
    invalid_message: &'static str,
    bounds_message: &'static str,
) -> Result<(u64, u64), PortError> {
    let mut parts = cursor.as_str().split(':');
    let through = parts.next().and_then(parse_positive_u64);
    let after = parts.next().and_then(parse_positive_u64);

    let (Some(through), Some(after)) = (through, after) else {
        return Err(PortError::validation(error_code, invalid_message));
    };
    if parts.next().is_some() {
        return Err(PortError::validation(error_code, invalid_message));
    }
    if after > through {
        return Err(PortError::validation(error_code, bounds_message));
    }

    Ok((through, after))
}

/// Pair a commit-ordered journal's bounds with its target-specific version.
pub(crate) fn encode_versioned(
    prefix: &'static str,
    through: u64,
    after: u64,
    error_code: &'static str,
    bounds_message: &'static str,
) -> Result<OpaqueCursor, PortError> {
    let positions = encode(through, after, error_code, bounds_message)?;
    OpaqueCursor::new(format!("{prefix}{}", positions.as_str()))
        .map_err(|error| PortError::invariant_violation(error_code, error.to_string()))
}

/// A valid legacy sequence cursor can have skipped a late commit. Restart
/// the retained journal rather than interpreting legacy bounds as positions.
pub(crate) fn decode_versioned(
    prefix: &'static str,
    legacy_prefix: &'static str,
    cursor: &OpaqueCursor,
    error_code: &'static str,
    invalid_message: &'static str,
    bounds_message: &'static str,
) -> Result<(u64, u64), PortError> {
    match cursor.as_str().strip_prefix(prefix) {
        Some(positions) => {
            let positions = OpaqueCursor::new(positions)
                .map_err(|_| PortError::validation(error_code, invalid_message))?;
            decode(&positions, error_code, invalid_message, bounds_message)
        }
        None => {
            let legacy_positions = cursor
                .as_str()
                .strip_prefix(legacy_prefix)
                .and_then(|value| OpaqueCursor::new(value).ok())
                .ok_or_else(|| PortError::validation(error_code, invalid_message))?;
            decode(
                &legacy_positions,
                error_code,
                invalid_message,
                bounds_message,
            )
            .map(|_| (0, 0))
        }
    }
}

fn parse_positive_u64(value: &str) -> Option<u64> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};
    use rustok_translation_targets::OpaqueCursor;

    const ERROR_CODE: &str = "product.translation_change_cursor_invalid";
    const BOUNDS_MESSAGE: &str = "Product translation change cursor bounds are invalid";

    fn decode_current(value: &str) -> Result<(u64, u64), rustok_api::PortError> {
        let cursor = OpaqueCursor::new(value).expect("opaque cursor");
        decode(
            &cursor,
            ERROR_CODE,
            "Product translation change cursor is invalid",
            BOUNDS_MESSAGE,
        )
    }

    #[test]
    fn unversioned_cursor_round_trips_bounded_and_tail_positions() {
        let bounded = encode(9, 4, ERROR_CODE, BOUNDS_MESSAGE).expect("bounded cursor");
        assert_eq!(bounded.as_str(), "9:4");
        assert_eq!(
            decode_current(bounded.as_str()).expect("bounded parse"),
            (9, 4)
        );

        let tail = encode(9, 9, ERROR_CODE, BOUNDS_MESSAGE).expect("tail cursor");
        assert_eq!(decode_current(tail.as_str()).expect("tail parse"), (9, 9));
    }

    #[test]
    fn decoder_rejects_legacy_noncanonical_and_out_of_bounds_values() {
        for invalid in [
            "v1:9:4",
            "v2:9:4",
            "0:1",
            "1:0",
            "01:1",
            "-1:1",
            "1:-1",
            "9:4:extra",
            "18446744073709551616:1",
        ] {
            assert!(decode_current(invalid).is_err(), "accepted {invalid}");
        }
        assert!(decode_current("3:4").is_err());
    }

    #[test]
    fn cursor_transport_rejects_a_plus_sign_before_decoding() {
        assert!(OpaqueCursor::new("+1:1").is_err());
    }

    #[test]
    fn encoder_rejects_invalid_bounds() {
        assert!(encode(0, 0, ERROR_CODE, BOUNDS_MESSAGE).is_err());
        assert!(encode(9, 0, ERROR_CODE, BOUNDS_MESSAGE).is_err());
        assert!(encode(3, 4, ERROR_CODE, BOUNDS_MESSAGE).is_err());
    }
}
