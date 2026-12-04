use super::*;

const AD_HOC: &str = "=identifier \"com.thelemail.desktop\"";

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

fn info_plist(id: &str, version: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\
         <plist version=\"1.0\"><dict>\
         <key>CFBundleIdentifier</key><string>{id}</string>\
         <key>CFBundleExecutable</key><string>thelemail</string>\
         <key>CFBundleShortVersionString</key><string>{version}</string>\
         </dict></plist>"
    )
}

fn bundle_at(dir: &Path, id: &str, version: &str) -> PathBuf {
    let app = dir.join("Thelemail.app");
    let macos = app.join("Contents").join("MacOS");
    std::fs::create_dir_all(&macos).expect("bundle");
    std::fs::copy("/usr/bin/true", macos.join("thelemail")).expect("executable");
    std::fs::write(
        app.join("Contents").join("Info.plist"),
        info_plist(id, version),
    )
    .expect("plist");
    let status = Command::new("/usr/bin/codesign")
        .args(["-f", "-s", "-", "-i", id])
        .arg(&app)
        .output()
        .expect("codesign");
    assert!(status.status.success(), "ad-hoc signing failed");
    app
}

fn signed_archive(id: &str, version: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = bundle_at(dir.path(), id, version);
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    builder
        .append_dir_all("Thelemail.app", &app)
        .expect("append");
    builder.into_inner().expect("tar").finish().expect("gzip")
}

fn stage_ad_hoc(root: &Path, archive: &[u8], expected: &str) -> Result<Staged, UpdateError> {
    stage_in(
        root,
        archive,
        &sha(archive),
        expected,
        "0.12.0",
        AD_HOC.to_owned(),
    )
}

fn empty(root: &Path) -> bool {
    std::fs::read_dir(root).map_or(true, |mut entries| entries.next().is_none())
}

#[test]
fn a_verified_bundle_is_swapped_in_and_its_staging_removed() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let installed = bundle_at(&base.path().join("Applications"), BUNDLE_ID, "0.12.0");
    let archive = signed_archive(BUNDLE_ID, "0.13.0");

    let staged = stage_ad_hoc(&root, &archive, "0.13.0").expect("staged");
    finish(staged, &installed).expect("installed");

    let info: plist::Dictionary =
        plist::from_file(installed.join("Contents").join("Info.plist")).expect("plist");
    assert_eq!(
        info.get("CFBundleShortVersionString")
            .and_then(plist::Value::as_string),
        Some("0.13.0")
    );
    assert!(empty(&root), "the old bundle and staging must be gone");
}

#[test]
fn a_bundle_changed_between_verification_and_swap_is_refused() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let installed = bundle_at(&base.path().join("Applications"), BUNDLE_ID, "0.12.0");
    let archive = signed_archive(BUNDLE_ID, "0.13.0");

    let staged = stage_ad_hoc(&root, &archive, "0.13.0").expect("staged");
    let executable = staged.app.join("Contents").join("MacOS").join("thelemail");
    let mut bytes = std::fs::read(&executable).expect("read");
    bytes.extend_from_slice(b"swapped");
    std::fs::write(&executable, bytes).expect("swap");

    assert_eq!(finish(staged, &installed).unwrap_err().code, "verify");
    let info: plist::Dictionary =
        plist::from_file(installed.join("Contents").join("Info.plist")).expect("plist");
    assert_eq!(
        info.get("CFBundleShortVersionString")
            .and_then(plist::Value::as_string),
        Some("0.12.0"),
        "the running app must stay in place"
    );
    assert!(empty(&root));
}

#[test]
fn an_archive_that_does_not_hash_to_the_manifest_is_refused_before_unpacking() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let archive = signed_archive(BUNDLE_ID, "0.13.0");
    let refused = stage_in(
        &root,
        &archive,
        &sha(b"something else"),
        "0.13.0",
        "0.12.0",
        AD_HOC.to_owned(),
    )
    .err()
    .expect("refused");
    assert_eq!(refused.code, "verify");
    assert!(empty(&root));
}

#[test]
fn a_bundle_signed_outside_the_pinned_team_is_refused() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let archive = signed_archive(BUNDLE_ID, "0.13.0");
    let refused = stage_in(
        &root,
        &archive,
        &sha(&archive),
        "0.13.0",
        "0.12.0",
        requirement("ABCDE12345").expect("requirement"),
    )
    .err()
    .expect("refused");
    assert_eq!(refused.code, "verify");
    assert!(empty(&root));
}

#[test]
fn a_bundle_with_another_identifier_is_refused() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let archive = signed_archive("com.example.other", "0.13.0");
    let refused = stage_ad_hoc(&root, &archive, "0.13.0")
        .err()
        .expect("refused");
    assert_eq!(refused.code, "verify");
    assert!(empty(&root));
}

#[test]
fn a_signed_older_or_equal_bundle_is_refused_even_when_the_manifest_agrees() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    for version in ["0.11.0", "0.12.0"] {
        let archive = signed_archive(BUNDLE_ID, version);
        let refused = stage_ad_hoc(&root, &archive, version)
            .err()
            .expect("refused");
        assert_eq!(refused.code, "verify");
    }
    let relabelled = signed_archive(BUNDLE_ID, "0.11.0");
    assert!(stage_ad_hoc(&root, &relabelled, "0.13.0").is_err());
    assert!(empty(&root));
}

#[test]
fn the_bundle_is_found_only_from_a_real_app_executable() {
    assert_eq!(
        bundle_of(Path::new(
            "/Applications/Thelemail.app/Contents/MacOS/thelemail"
        )),
        Some(PathBuf::from("/Applications/Thelemail.app"))
    );
    assert_eq!(
        bundle_of(Path::new(
            "/Users/me/Apps/Mail 2.app/Contents/MacOS/thelemail"
        )),
        Some(PathBuf::from("/Users/me/Apps/Mail 2.app"))
    );
    assert_eq!(bundle_of(Path::new("/repo/target/debug/thelemail")), None);
    assert_eq!(bundle_of(Path::new("/tmp/Evil/Contents/MacOS/bin")), None);
}

#[test]
fn the_relaunch_target_comes_from_the_bundle_plist() {
    let base = tempfile::tempdir().expect("tempdir");
    let app = bundle_at(base.path(), BUNDLE_ID, "0.13.0");
    assert_eq!(executable_name(&app).expect("name"), "thelemail");
    std::fs::write(
        app.join("Contents").join("Info.plist"),
        info_plist(BUNDLE_ID, "0.13.0").replace(">thelemail<", ">../../evil<"),
    )
    .expect("plist");
    assert!(executable_name(&app).is_err());
}

#[test]
fn translocated_read_only_and_foreign_volume_locations_refuse_to_update() {
    assert_eq!(
        location_problem(Path::new(
            "/private/var/folders/xy/T/AppTranslocation/ABCD/d/Thelemail.app"
        )),
        Some("translocated")
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = dir.path().join("Thelemail.app");
    std::fs::create_dir(&bundle).expect("bundle");
    assert_eq!(location_problem_for(&bundle, dir.path()), None);
    assert_eq!(
        location_problem_for(&bundle, Path::new("/dev")),
        Some("other-volume")
    );

    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).expect("chmod");
    assert_eq!(location_problem_for(&bundle, dir.path()), Some("read-only"));
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[test]
fn the_unpacked_bundle_must_match_the_release_and_be_newer() {
    assert!(check_identity(Some(BUNDLE_ID), Some("0.13.0"), "0.13.0", "0.12.0").is_ok());
    assert!(
        check_identity(Some(BUNDLE_ID), Some("0.11.0"), "0.13.0", "0.12.0").is_err(),
        "an old signed build relabelled as new must be refused"
    );
    assert!(
        check_identity(Some(BUNDLE_ID), Some("0.12.0"), "0.12.0", "0.12.0").is_err(),
        "reinstalling the running version is not an update"
    );
    assert!(
        check_identity(Some(BUNDLE_ID), Some("0.11.0"), "0.11.0", "0.12.0").is_err(),
        "a downgrade must be refused even when the manifest agrees"
    );
    assert!(
        check_identity(
            Some("com.example.other"),
            Some("0.13.0"),
            "0.13.0",
            "0.12.0"
        )
        .is_err()
    );
    assert!(check_identity(Some(BUNDLE_ID), None, "0.13.0", "0.12.0").is_err());
}

#[test]
fn only_a_well_formed_team_id_reaches_the_code_requirement() {
    let req = requirement("ABCDE12345").expect("requirement");
    assert!(req.contains("certificate leaf[subject.OU] = \"ABCDE12345\""));
    assert!(req.contains(&format!("identifier \"{BUNDLE_ID}\"")));
    for hostile in [
        "",
        "abcde12345",
        "ABCDE1234",
        "ABC\" or true",
        "ABCDE123456",
    ] {
        assert!(requirement(hostile).is_err(), "accepted {hostile:?}");
    }
}

#[test]
fn unpacking_yields_the_single_app_bundle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let archive = archive_with(&[("Thelemail.app/Contents/MacOS/thelemail", b"bin")]);
    let app = unpack(&archive, dir.path()).expect("unpack");
    assert_eq!(app, dir.path().join("Thelemail.app"));
}

#[test]
fn an_archive_without_exactly_one_bundle_is_refused() {
    let two = archive_with(&[
        ("Thelemail.app/Contents/Info.plist", b"x"),
        ("Other.app/Contents/Info.plist", b"x"),
    ]);
    assert!(unpack(&two, tempfile::tempdir().expect("tempdir").path()).is_err());

    let loose = archive_with(&[("payload", b"x")]);
    assert!(unpack(&loose, tempfile::tempdir().expect("tempdir").path()).is_err());
}

#[test]
fn a_failed_stage_leaves_nothing_behind() {
    let base = tempfile::tempdir().expect("tempdir");
    let root = base.path().join("updates");
    let archive = archive_with(&[("Thelemail.app/Contents/Info.plist", b"not a plist")]);
    assert!(stage_ad_hoc(&root, &archive, "0.13.0").is_err());
    assert!(empty(&root));
}

#[test]
fn the_swap_exchanges_both_bundles_atomically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let current = dir.path().join("Thelemail.app");
    let staged = dir.path().join("staged.app");
    std::fs::create_dir(&current).expect("current");
    std::fs::create_dir(&staged).expect("staged");
    std::fs::write(current.join("marker"), "old").expect("old");
    std::fs::write(staged.join("marker"), "new").expect("new");

    swap(&staged, &current).expect("swap");
    assert_eq!(
        std::fs::read_to_string(current.join("marker")).expect("read"),
        "new"
    );
    assert_eq!(
        std::fs::read_to_string(staged.join("marker")).expect("read"),
        "old"
    );

    assert!(
        swap(&dir.path().join("missing"), &current).is_err(),
        "a failed swap must report instead of half-moving"
    );
    assert_eq!(
        std::fs::read_to_string(current.join("marker")).expect("read"),
        "new"
    );
}

#[test]
fn leftover_tauri_staging_directories_are_swept_and_nothing_else_is() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = dir.path().join("Thelemail.app");
    std::fs::create_dir(&bundle).expect("bundle");
    let leftover = dir
        .path()
        .join(format!("{LEGACY_STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&leftover).expect("leftover");
    let lookalike = dir
        .path()
        .join(format!("{LEGACY_STAGING_PREFIX}not-a-uuid"));
    std::fs::create_dir(&lookalike).expect("lookalike");

    sweep(&bundle);
    assert!(!leftover.exists());
    assert!(lookalike.exists());
    assert!(bundle.exists());
}

fn archive_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, path, *data)
            .expect("append");
    }
    builder.into_inner().expect("tar").finish().expect("gzip")
}
