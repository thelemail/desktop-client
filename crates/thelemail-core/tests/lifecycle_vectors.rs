use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::Value;
use thelemail_core::account::plans::format_bytes;
use thelemail_core::api::billing::Subscription;
use thelemail_core::lifecycle::{
    self, Dates, can_confirm, days_between, days_left, entry_point_visible, groups,
    ineligible_message, ladder_for, parse_preview, scheduled_line, sort_impact,
    store_cancel_required, target_plan_name, timeline_fill, timeline_here,
};
use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat, set_locale};

#[derive(Deserialize)]
struct Cases {
    previews: Vec<PreviewCase>,
    subscriptions: Vec<SubscriptionCase>,
    bytes: Vec<BytesCase>,
    ladders: Vec<LadderCase>,
    between: Vec<BetweenCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewCase {
    locale: String,
    raw: Value,
    eligible: bool,
    blocked: bool,
    findings: Vec<FindingCase>,
    sorted: Vec<String>,
    groups: Vec<GroupCase>,
    can_confirm: bool,
    target_plan_name: String,
    store_cancel_required: bool,
    ineligible: Option<String>,
}

#[derive(Deserialize)]
struct FindingCase {
    capability: String,
    severity: String,
    title: String,
    summary: String,
    domains: Option<usize>,
    mailboxes: Option<usize>,
}

#[derive(Deserialize)]
struct GroupCase {
    severity: String,
    heading: String,
    capabilities: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionCase {
    locale: String,
    sub: Option<Subscription>,
    entry_point_visible: bool,
    scheduled_line: Option<String>,
}

#[derive(Deserialize)]
struct BytesCase {
    locale: String,
    bytes: u64,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LadderCase {
    now: i64,
    end: i64,
    suspend: i64,
    remove: i64,
    day: i64,
    to_suspend: i64,
    to_delete: i64,
}

#[derive(Deserialize)]
struct BetweenCase {
    from: i64,
    to: i64,
    days: i64,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/lifecycle/cases.json"
    )))
    .expect("lifecycle fixtures")
}

fn use_locale(code: &str) {
    set_locale(match code {
        "de" => Locale::De,
        "fr" => Locale::Fr,
        "pt" => Locale::Pt,
        _ => Locale::En,
    });
}

fn utc() -> DateStyle {
    let mut style = DateStyle::current(DateFormat::Dmy, TimeFormat::H24);
    style.time_zone = TimeZone::UTC;
    style
}

#[test]
fn lifecycle_rules_match_the_web() {
    let cases = cases();
    for case in &cases.previews {
        use_locale(&case.locale);
        let preview = parse_preview(&case.raw);
        let ctx = format!("{} {}", case.locale, case.raw);
        assert_eq!(preview.eligible, case.eligible, "{ctx}");
        assert_eq!(preview.blocked, case.blocked, "{ctx}");
        assert_eq!(preview.findings.len(), case.findings.len(), "{ctx}");
        for (got, want) in preview.findings.iter().zip(&case.findings) {
            assert_eq!(got.capability, want.capability, "{ctx}");
            assert_eq!(got.severity.as_str(), want.severity, "{ctx}");
            assert_eq!(got.title, want.title, "{ctx}");
            assert_eq!(got.summary, want.summary, "{ctx}");
            assert_eq!(got.domains.as_ref().map(Vec::len), want.domains, "{ctx}");
            assert_eq!(
                got.mailboxes.as_ref().map(Vec::len),
                want.mailboxes,
                "{ctx}"
            );
        }
        let sorted: Vec<_> = sort_impact(&preview.findings)
            .into_iter()
            .map(|f| f.capability)
            .collect();
        assert_eq!(sorted, case.sorted, "{ctx}");
        let got: Vec<_> = groups(&preview)
            .into_iter()
            .map(|g| {
                (
                    g.severity.as_str().to_owned(),
                    g.heading,
                    g.findings
                        .into_iter()
                        .map(|f| f.capability)
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let want: Vec<_> = case
            .groups
            .iter()
            .map(|g| {
                (
                    g.severity.clone(),
                    g.heading.clone(),
                    g.capabilities.clone(),
                )
            })
            .collect();
        assert_eq!(got, want, "{ctx}");
        assert_eq!(can_confirm(Some(&preview)), case.can_confirm, "{ctx}");
        assert_eq!(
            target_plan_name(Some(&preview)),
            case.target_plan_name,
            "{ctx}"
        );
        assert_eq!(
            store_cancel_required(Some(&preview)),
            case.store_cancel_required,
            "{ctx}"
        );
        assert_eq!(
            ineligible_message(Some(&preview), "Calloway"),
            case.ineligible,
            "{ctx}"
        );
    }
    for case in &cases.subscriptions {
        use_locale(&case.locale);
        assert_eq!(
            entry_point_visible(case.sub.as_ref()),
            case.entry_point_visible,
            "{} {:?}",
            case.locale,
            case.sub
        );
        assert_eq!(
            scheduled_line(case.sub.as_ref(), &utc()),
            case.scheduled_line,
            "{} {:?}",
            case.locale,
            case.sub
        );
    }
    for case in &cases.bytes {
        use_locale(&case.locale);
        assert_eq!(
            format_bytes(case.bytes),
            case.text,
            "{} {}",
            case.locale,
            case.bytes
        );
    }
    set_locale(Locale::En);
    for case in &cases.ladders {
        let dates = Dates {
            end: case.end,
            suspend: case.suspend,
            remove: case.remove,
        };
        let ladder = ladder_for(case.now, &dates);
        assert_eq!(
            (ladder.day, ladder.to_suspend, ladder.to_delete),
            (case.day, case.to_suspend, case.to_delete),
            "now {}",
            case.now
        );
    }
    for case in &cases.between {
        assert_eq!(days_between(case.from, case.to), case.days);
    }
}

#[test]
fn nothing_to_confirm_without_a_preview() {
    assert!(!can_confirm(None));
    assert!(!store_cancel_required(None));
    assert_eq!(ineligible_message(None, "x"), None);
    assert!(!entry_point_visible(None));
}

#[test]
fn deletion_days_round_up_and_stop_at_zero() {
    let day = lifecycle::MS_PER_DAY;
    assert_eq!(days_left(0, 0), 0);
    assert_eq!(days_left(1, 0), 1);
    assert_eq!(days_left(day, 0), 1);
    assert_eq!(days_left(day + 1, 0), 2);
    assert_eq!(days_left(29 * day + 5, 0), 30);
    assert_eq!(days_left(0, day * 3), 0);
}

#[test]
fn the_timeline_fills_half_by_suspension_and_all_by_deletion() {
    assert_eq!(timeline_fill(-3), 0.0);
    assert_eq!(timeline_fill(0), 0.0);
    assert_eq!(timeline_fill(15), 25.0);
    assert_eq!(timeline_fill(30), 50.0);
    assert_eq!(timeline_fill(60), 75.0);
    assert_eq!(timeline_fill(90), 100.0);
    assert_eq!(timeline_fill(400), 100.0);
    assert_eq!(timeline_here(-1), None);
    assert_eq!(timeline_here(0), Some(0));
    assert_eq!(timeline_here(29), Some(0));
    assert_eq!(timeline_here(30), Some(1));
    assert_eq!(timeline_here(90), Some(2));
}

#[test]
fn the_context_reads_server_dates_and_storage() {
    let info: thelemail_core::api::me::LifecycleInfo = serde_json::from_str(
        r#"{"stage":"grace","day0":"2026-10-01T00:00:00Z","suspendAt":"2026-10-31T00:00:00Z","deletionDate":"2026-12-30T00:00:00Z","expiryScreenShown":true,"welcomeBack":{"bounceFrom":"suspended"}}"#,
    )
    .unwrap();
    let sub: Subscription = serde_json::from_str(
        r#"{"status":"canceled","entitled":false,"cancelAtPeriodEnd":false,"storageBytesUsed":3758096384}"#,
    )
    .unwrap();
    let now = lifecycle::parse_ms("2026-10-11T12:00:00Z").unwrap();
    let ctx = lifecycle::context(Some(&info), Some(&sub), now, None);
    assert_eq!(ctx.grace_days, 30);
    assert_eq!(ctx.retention_days, 90);
    assert_eq!(
        (ctx.ladder.day, ctx.ladder.to_suspend, ctx.ladder.to_delete),
        (10, 19, 79)
    );
    assert!(ctx.came_from_suspended);
    assert_eq!(ctx.mailbox_gb, 4);
    let bare = lifecycle::context(None, None, now, None);
    assert_eq!(bare.mailbox_gb, 15);
    assert!(!bare.came_from_suspended);
    assert_eq!(bare.retention_days, 0);
}
