use super::*;
use crate::directory::tests::{rig, unlock};
use crate::stub::json as reply;

fn meta(favorite: bool) -> Meta {
    Meta {
        name: "Clients / 2026 🙂".into(),
        color: Some("pine".into()),
        favorite,
    }
}

#[tokio::test]
async fn a_sealed_meta_opens_with_the_own_key() {
    let (_stub, core, account) = rig(|_, _| reply("500 Internal Server Error", "{}")).await;
    let key = unlock(&core, &account);
    for favorite in [false, true] {
        let sealed = seal_with(core.keystore(), &account, &meta(favorite)).unwrap();
        assert_eq!(sealed.schema_version, META_SCHEMA_VERSION);
        assert_eq!(
            hex::encode(STANDARD.decode(&sealed.fingerprint).unwrap()),
            key["fingerprint"].as_str().unwrap().to_lowercase()
        );
        assert_eq!(
            open_meta(core.keystore(), &account, &sealed.sealed_meta),
            Some(meta(favorite))
        );
    }
}

#[tokio::test]
async fn a_locked_account_cannot_seal() {
    let (_stub, core, account) = rig(|_, _| reply("500 Internal Server Error", "{}")).await;
    assert_eq!(
        seal_with(core.keystore(), &account, &meta(false)),
        Err(SealError::Locked)
    );
    assert_eq!(open_meta(core.keystore(), &account, "AAAA"), None);
}
