use std::time::{Duration, Instant};

const LONGEST: Duration = Duration::from_secs(366 * 24 * 60 * 60);

pub fn after(wait: Duration) -> Instant {
    Instant::now() + wait.min(LONGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_no_clock_can_hold_is_capped() {
        let now = Instant::now();
        let far = after(Duration::from_secs(u64::MAX));
        assert!(far >= now + LONGEST);
        assert!(far <= Instant::now() + LONGEST);
        assert!(after(Duration::from_secs(5)) <= Instant::now() + Duration::from_secs(5));
    }
}
