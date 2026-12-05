use thelemail_i18n::{Locale, m, set_locale};

use super::Membership;
use super::rules::{self, Action, Rights};
use crate::account::plans::InviteMode;
use crate::api::billing::WorkspaceType;
use crate::api::domains::CustomDomain;
use crate::api::workspaces::{Invite, InviteKind, Member, MemberRole, Workspace};
use crate::api::{ApiError, ErrorBody, ErrorCode};

const OWNER: &str = "a-owner";
const ADMIN: &str = "a-admin";
const MEMBER: &str = "a-member";

fn member(id: &str, role: MemberRole) -> Member {
    Member {
        account_id: id.into(),
        role,
        email: format!("{id}@thelemail.test"),
        full_name: id.into(),
    }
}

fn invite(id: &str, kind: InviteKind, domain: Option<&str>) -> Invite {
    Invite {
        id: id.into(),
        kind,
        email: format!("{id}@calloway.test"),
        role: MemberRole::Member,
        custom_domain_id: domain.map(str::to_owned),
        deliver_to: None,
        expires_at: "2026-12-12T10:00:00Z".into(),
    }
}

fn family(kind: WorkspaceType) -> Membership {
    Membership {
        workspace: Workspace {
            id: "w1".into(),
            owner_account_id: OWNER.into(),
            kind,
            name: "Calloways".into(),
            catch_all_address_id: None,
        },
        members: vec![
            member(OWNER, MemberRole::Owner),
            member(ADMIN, MemberRole::Admin),
            member(MEMBER, MemberRole::Member),
        ],
        invites: vec![invite("i1", InviteKind::Join, None)],
        hosted: vec!["thelemail.test".into()],
        default_domain: "thelemail.test".into(),
    }
}

fn domain(id: &str, usable: bool) -> CustomDomain {
    let at = if usable {
        r#""2026-12-01T10:00:00Z""#
    } else {
        "null"
    };
    serde_json::from_str(&format!(
        r#"{{"id":"{id}","domain":"calloway.test","status":"owned","ownershipVerifiedAt":{at},"mxVerifiedAt":{at},"dkimVerifiedAt":{at},"spfVerifiedAt":{at},"dmarcVerifiedAt":{at}}}"#
    ))
    .expect("domain")
}

fn refusal(code: &str) -> ApiError {
    ApiError::Conflict(Some(ErrorBody {
        code: ErrorCode::from(code.to_owned()),
        message: String::new(),
        request_id: None,
        retry_after_seconds: None,
    }))
}

#[test]
fn seats_count_members_and_pending_invites() {
    let ws = family(WorkspaceType::Family);
    assert_eq!(ws.seats_used(), 4);
    assert!(rules::has_room(&WorkspaceType::Family, 4, Some(6)));
    assert!(!rules::has_room(&WorkspaceType::Family, 6, Some(6)));
    assert!(rules::has_room(&WorkspaceType::Family, 9, None));
    assert!(rules::has_room(&WorkspaceType::Business, 9, Some(3)));
}

#[test]
fn only_the_owner_changes_roles_and_nobody_touches_the_owner_or_themselves() {
    let ws = family(WorkspaceType::Business);
    let owner = &ws.members[0];
    let admin = &ws.members[1];
    let plain = &ws.members[2];

    assert_eq!(ws.member_rights(OWNER, owner), Rights::default());
    assert_eq!(
        ws.member_rights(OWNER, admin),
        Rights {
            demote: true,
            remove: true,
            ..Rights::default()
        }
    );
    assert_eq!(
        ws.member_rights(OWNER, plain),
        Rights {
            promote: true,
            remove: true,
            ..Rights::default()
        }
    );
    assert_eq!(
        ws.member_rights(ADMIN, plain),
        Rights {
            remove: true,
            ..Rights::default()
        }
    );
    assert_eq!(ws.member_rights(ADMIN, admin), Rights::default());
    assert_eq!(ws.member_rights(ADMIN, owner), Rights::default());
    assert!(!ws.member_rights(MEMBER, admin).any());
}

#[test]
fn invites_are_revoked_by_managers_and_resent_while_their_domain_is_usable() {
    let ws = family(WorkspaceType::Business);
    let join = invite("i1", InviteKind::Join, None);
    let live = invite("i2", InviteKind::Provision, Some("d1"));
    let broken = invite("i3", InviteKind::Provision, Some("d2"));
    let gone = invite("i4", InviteKind::Provision, Some("d9"));
    let domains = [domain("d1", true), domain("d2", false)];

    assert!(ws.invite_rights(ADMIN, &join, &domains).revoke);
    assert!(!ws.invite_rights(MEMBER, &join, &domains).revoke);
    assert!(rules::can_resend(&join, &domains));
    assert!(rules::can_resend(&live, &domains));
    assert!(!rules::can_resend(&broken, &domains));
    assert!(rules::can_resend(&gone, &domains));
}

#[test]
fn inviting_needs_a_manager_an_invitable_workspace_and_a_usable_domain_when_provisioning() {
    let ws = family(WorkspaceType::Business);
    assert!(ws.may_invite(OWNER, InviteMode::Domain, 1));
    assert!(!ws.may_invite(OWNER, InviteMode::Domain, 0));
    assert!(!ws.may_invite(MEMBER, InviteMode::Domain, 1));
    assert!(ws.may_invite(ADMIN, InviteMode::ExistingAccount, 0));
    assert!(!ws.may_invite(OWNER, InviteMode::None, 1));
    let solo = family(WorkspaceType::Personal);
    assert!(!solo.may_invite(OWNER, InviteMode::Domain, 1));

    assert!(rules::domain_gated(InviteMode::Domain, true, 0));
    assert!(!rules::domain_gated(InviteMode::Domain, false, 0));
    assert!(!rules::domain_gated(InviteMode::Domain, true, 1));
    assert!(!rules::domain_gated(InviteMode::ExistingAccount, true, 0));
}

#[test]
fn only_members_of_a_free_family_leave_and_owners_of_shared_workspaces_cannot_delete() {
    let ws = family(WorkspaceType::Family);
    assert!(ws.can_leave(MEMBER, true));
    assert!(ws.can_leave(ADMIN, true));
    assert!(!ws.can_leave(OWNER, true));
    assert!(!ws.can_leave(MEMBER, false));
    assert!(!ws.can_leave("stranger", true));

    assert!(ws.deletion_blocked(OWNER));
    assert!(!ws.deletion_blocked(MEMBER));
    let mut alone = family(WorkspaceType::Personal);
    alone.members.truncate(1);
    assert!(!alone.deletion_blocked(OWNER));
}

#[test]
fn family_invites_are_checked_before_they_are_sent() {
    set_locale(Locale::En);
    let ws = family(WorkspaceType::Family);
    let own = "a-owner@thelemail.test";
    assert_eq!(ws.family_invite_problem("  ", own), None);
    assert_eq!(
        ws.family_invite_problem("bo", own),
        Some(m::settings_ceremony_family_invite_err_full_address(
            "thelemail.test"
        ))
    );
    assert_eq!(
        ws.family_invite_problem("bo@gmail.test", own),
        Some(m::settings_ceremony_family_invite_err_shared_only(
            "thelemail.test"
        ))
    );
    assert_eq!(
        ws.family_invite_problem("A-Owner@thelemail.test", own),
        Some(m::settings_ceremony_family_invite_err_own().to_owned())
    );
    assert_eq!(
        ws.family_invite_problem("a-member@thelemail.test", own),
        Some(m::settings_ceremony_family_invite_err_member(
            "a-member@thelemail.test"
        ))
    );
    let mut pending = ws.clone();
    pending.invites[0].email = "bo@thelemail.test".into();
    assert_eq!(
        pending.family_invite_problem(" Bo@thelemail.test ", own),
        Some(m::settings_ceremony_family_invite_err_invited(
            "bo@thelemail.test"
        ))
    );
    assert_eq!(ws.family_invite_problem("bo@thelemail.test", own), None);

    let mut unknown = ws.clone();
    unknown.hosted.clear();
    assert_eq!(unknown.family_invite_problem("bo@gmail.test", own), None);
}

#[test]
fn addresses_already_in_the_workspace_are_taken() {
    let ws = family(WorkspaceType::Business);
    assert!(ws.taken("A-Admin@thelemail.test"));
    assert!(ws.taken("i1@calloway.test"));
    assert!(!ws.taken("new@calloway.test"));
}

#[test]
fn refusals_read_like_the_web() {
    set_locale(Locale::En);
    let limited = ApiError::RateLimited {
        retry_after: None,
        body: Some(ErrorBody {
            code: ErrorCode::RateLimited,
            message: String::new(),
            request_id: None,
            retry_after_seconds: None,
        }),
    };
    assert_eq!(
        rules::action_error(&limited, Action::Resend, "Ada"),
        m::settings_member_err_resend_too_soon()
    );
    assert_eq!(
        rules::action_error(&limited, Action::Remove, "Ada"),
        m::settings_member_err_rate_limited()
    );
    assert_eq!(
        rules::action_error(&refusal("conflict"), Action::Revoke, "Ada"),
        m::settings_member_err_invite_settled()
    );
    assert_eq!(
        rules::action_error(&refusal("conflict"), Action::Promote, "Ada"),
        m::settings_member_err_conflict()
    );
    assert_eq!(
        rules::action_error(&ApiError::Network, Action::Demote, "Ada"),
        m::settings_member_err_demote("Ada")
    );
    assert_eq!(
        rules::invite_error(&refusal("conflict")),
        m::settings_member_err_invite_conflict()
    );
    assert_eq!(
        rules::family_invite_error(&refusal("family_full"), "bo@x", Some(6), "x"),
        m::settings_family_invite_err_full(6)
    );
    assert_eq!(
        rules::family_invite_error(&refusal("family_full"), "bo@x", None, "x"),
        m::settings_family_invite_err_full_generic()
    );
    assert_eq!(
        rules::family_invite_error(
            &refusal("invitee_domain_not_shared"),
            "bo@x",
            None,
            "thelemail.test"
        ),
        m::settings_family_invite_err_domain_not_shared("bo@x", "thelemail.test")
    );
    assert_eq!(
        rules::family_invite_error(&ApiError::Network, "bo@x", None, "x"),
        m::settings_family_invite_err_default()
    );
    assert_eq!(
        rules::invite_link("http://localhost:5173/", "tok"),
        "http://localhost:5173/invite/tok"
    );
}

#[test]
fn accept_refusals_name_the_inviter_or_fall_back() {
    set_locale(Locale::En);
    assert_eq!(
        rules::accept_invite_error(&refusal("family_full"), " Ada "),
        m::settings_family_accept_err_full("Ada")
    );
    assert_eq!(
        rules::accept_invite_error(&refusal("not_found"), "  "),
        m::settings_family_accept_err_not_found(m::settings_family_accept_whoever())
    );
    assert_eq!(
        rules::accept_invite_error(&refusal("invite_not_acceptable"), "Ada"),
        m::settings_family_accept_err_not_acceptable()
    );
    assert_eq!(
        rules::accept_invite_error(&refusal("invitee_store_billed"), "Ada"),
        m::settings_family_accept_err_store_billed()
    );
    assert_eq!(
        rules::accept_invite_error(&ApiError::Network, "Ada"),
        m::settings_family_accept_err_default()
    );
}

#[test]
fn delivery_addresses_follow_the_web_shape_check() {
    for ok in ["jules@gmail.com", "a.b@mail.example.org", "J@X.IO"] {
        assert!(rules::plausible_delivery(ok), "{ok}");
    }
    for bad in [
        "",
        "jules",
        "jules@",
        "@gmail.com",
        "jules@gmail",
        "jules@gmail.c",
        "jules@gmail.c0m",
        "ju les@gmail.com",
        "a@b@c.com",
        "jules@.com",
    ] {
        assert!(!rules::plausible_delivery(bad), "{bad}");
    }
}
