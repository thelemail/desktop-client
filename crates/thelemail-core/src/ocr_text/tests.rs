use super::*;

fn due(attempts: i64, slice: i64, ms: i64) -> OcrDue {
    OcrDue {
        source_id: "m1".to_owned(),
        attachment_id: "a1".to_owned(),
        content_rev: 2,
        filename: "scan.pdf".to_owned(),
        mime: "application/pdf".to_owned(),
        from: 4,
        langs: None,
        attempts,
        slice,
        ms,
    }
}

#[test]
fn a_page_marks_the_last_one_and_caps_confidence() {
    let step = step_of(OcrPage::Page {
        page: 3,
        pages: 3,
        text: "Hafen".to_owned(),
        confidence: 140,
        reduced: false,
        image: false,
    });
    assert_eq!(
        step,
        Step::Page {
            page: 3,
            text: "Hafen".to_owned(),
            confidence: 100,
            last: true,
            image: false,
        }
    );
}

#[test]
fn a_file_past_the_page_cap_stays_partial() {
    assert_eq!(
        step_of(OcrPage::Done { pages: 12 }),
        Step::Settle {
            state: coverage::COMPLETE,
            through: Some(12)
        }
    );
    assert_eq!(
        step_of(OcrPage::Done { pages: 900 }),
        Step::Settle {
            state: coverage::PARTIAL,
            through: Some(scan::FILE_PAGES as i64)
        }
    );
    assert_eq!(
        step_of(OcrPage::Limit),
        Step::Settle {
            state: coverage::PARTIAL,
            through: None
        }
    );
    assert_eq!(
        step_of(OcrPage::PasswordRequired),
        Step::Settle {
            state: coverage::FAILED,
            through: None
        }
    );
}

#[test]
fn crashes_retry_twice_then_fail_and_a_missing_helper_always_waits() {
    assert!(matches!(
        step_of_fail(Fail::Crashed, &due(0, 0, 0), 0),
        Step::Defer(_)
    ));
    assert!(matches!(
        step_of_fail(Fail::TimedOut, &due(1, 0, 0), 0),
        Step::Defer(_)
    ));
    assert_eq!(
        step_of_fail(Fail::TimedOut, &due(2, 0, 0), 0),
        Step::Settle {
            state: coverage::FAILED,
            through: None
        }
    );
    assert!(matches!(
        step_of_fail(Fail::Unavailable, &due(9, 0, 0), 0),
        Step::Defer(_)
    ));
}

#[test]
fn the_document_budget_is_fifty_pages_or_sixty_seconds() {
    assert!(!spent(&due(0, 49, 59_999)));
    assert!(spent(&due(0, 50, 0)));
    assert!(spent(&due(0, 0, 60_000)));
}

#[test]
fn backoff_grows_and_stops_at_an_hour() {
    assert_eq!(backoff(0), NETWORK_BACKOFF);
    assert_eq!(backoff(1), NETWORK_BACKOFF * 2);
    assert_eq!(backoff(40), MAX_BACKOFF);
}
