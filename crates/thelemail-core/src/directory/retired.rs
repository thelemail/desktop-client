pub const RETIRED_KEY_SKEW_MS: i64 = 5 * 60 * 1000;

pub fn before_retirement(millis: Option<i64>, retired_at_millis: i64) -> bool {
    millis.is_some_and(|m| m < retired_at_millis.saturating_add(RETIRED_KEY_SKEW_MS))
}

pub fn signed_while_current(
    server_millis: Option<i64>,
    signed_at_millis: Option<i64>,
    retired_at_millis: i64,
) -> bool {
    before_retirement(server_millis, retired_at_millis)
        && before_retirement(signed_at_millis, retired_at_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETIRED: i64 = 1_790_000_000_000;

    #[test]
    fn the_skew_window_ends_five_minutes_after_retirement() {
        assert!(before_retirement(
            Some(RETIRED + RETIRED_KEY_SKEW_MS - 1),
            RETIRED
        ));
        assert!(!before_retirement(
            Some(RETIRED + RETIRED_KEY_SKEW_MS),
            RETIRED
        ));
        assert!(!before_retirement(None, RETIRED));
    }

    #[test]
    fn both_clocks_must_fall_before_retirement() {
        assert!(signed_while_current(
            Some(RETIRED),
            Some(RETIRED - 1),
            RETIRED
        ));
        assert!(!signed_while_current(
            Some(RETIRED + RETIRED_KEY_SKEW_MS),
            Some(RETIRED),
            RETIRED
        ));
        assert!(!signed_while_current(Some(RETIRED), None, RETIRED));
    }
}
