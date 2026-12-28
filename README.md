# Thelemail desktop client

The macOS and Windows client for [Thelemail](https://thelemail.com), an end-to-end encrypted email service. It is a native Rust application drawn with [GPUI](https://www.gpui.rs), with its own keystore, an encrypted local mirror of the mailbox and a background sync loop.

Private keys stay in the Rust process. Received HTML is sanitized and drawn natively. Heavily designed mail goes to a system webview with JavaScript disabled, a `default-src 'none'` content security policy, no network access and no navigation. PDFs are rendered in a separate sandboxed process.

## Architecture

| Path | Contents |
| --- | --- |
| `app/` | The application: windows, mail, compose, settings, tray and updater |
| `crates/thelemail-core/` | Accounts, sessions, sync, realtime updates, notifications and directory checks |
| `crates/thelemail-trust/`, `crates/thelemail-trust-sys/` | Bindings to the Go `trust` module: OpenPGP, OPAQUE, the account master key, directory and transparency log verification |
| `crates/thelemail-keystore/` | Unlocked vaults and the operations the app is allowed to ask for |
| `crates/thelemail-store/` | The encrypted per-account mirror |
| `crates/thelemail-search/` | Full-text search and query parsing |
| `crates/thelemail-mime/` | MIME extraction and PGP/MIME assembly |
| `crates/thelemail-render/`, `crates/thelemail-body/` | HTML sanitizer and the native message renderer |
| `crates/thelemail-preview*/` | The sandboxed PDF helper, its host and their protocol |
| `crates/thelemail-api/` | HTTP transport, restricted to the configured API and submission origins |
| `crates/thelemail-ui/`, `crates/thelemail-i18n/` | Design system and translations |
| `crates/thelemail-release/` | Release key, manifest signing and update verification |

Mail is mirrored into a per-account SQLCipher database with a SQLite FTS5 index, so search and reading work offline and never leave the machine. The database key is a random 256-bit value held in the macOS keychain, bound to the device where the signed build's entitlements allow it. On Windows it is held in the Credential Manager of the signed-in user, stored for this machine only so it never roams with the profile. How much mail to keep is asked on first run and can be changed later.

## Cryptography

OpenPGP, OPAQUE, the account key schedule and transparency log verification come from the Go module `github.com/thelemail/trust`, pinned in `trust/go.mod` and linked as a static library.

| Crate | Used for |
| --- | --- |
| `bip39` | Recovery phrase generation |
| `rusqlite` (SQLCipher) | Encryption of the local mirror at rest |
| `security-framework` | Keychain storage of the mirror key on macOS |
| `windows-sys` | Credential Manager storage of the mirror key on Windows |

The wire formats are byte-compatible with the browser client: an account can be used from either. The interop tests run against the corpus in `fixtures/`, generated from the web client and the server code.

## Development

Requires Rust, Go and read access to the `trust` module (`GOPRIVATE=github.com/thelemail/*`).

```bash
cargo run -p thelemail
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Two source files are generated from inputs in this repository. After changing an input, run the matching command and commit the result:

| Input | Command |
| --- | --- |
| `messages/*.json` | `cargo xtask i18n` |
| `crates/thelemail-ui/styles/*.css` | `cargo xtask tokens` |

On Windows the build needs the MSVC build tools and a native Perl for the vendored OpenSSL. Git Bash ships a Perl that OpenSSL refuses, so point the build at Strawberry Perl:

```bash
export OPENSSL_SRC_PERL='C:\Strawberry\perl\bin\perl.exe'
```

## Configuration

A release build needs no configuration: the API and submission origins are compiled in, and so are the trust roots in `crates/thelemail-core/roots/`. For development the following override them at runtime. Only a debug build reads them.

| Variable | Meaning |
| --- | --- |
| `THELEMAIL_DESKTOP_API_BASE_URL` | Base URL of the Thelemail API |
| `THELEMAIL_DESKTOP_SUBMISSION_BASE_URL` | Base URL of the mail submission service |
| `THELEMAIL_DESKTOP_WEB_ORIGIN` | Origin the app hands off to for billing, and the `Origin` it presents to the API |

Requests to any other host are refused by the transport rather than merely discouraged.

## Updates

The app never installs anything on its own. About a minute after launch and then every six hours it fetches `latest.json` from the latest GitHub release, and when a newer version is listed it shows a banner in the mail view and an entry under Settings, About & updates. Nothing is downloaded until the person using the app chooses Install. Later hides that version for three days; a newer release shows up straight away.

On macOS, choosing Install downloads `Thelemail_<version>_universal.app.tar.gz` and accepts it only if all of these hold:

1. The archive carries a minisign signature from the release key whose public half is pinned in `crates/thelemail-release/src/lib.rs`.
2. The unpacked bundle is `com.thelemail.desktop`, its version equals the one the manifest announced, and that version is newer than the running one. An older signed build relabelled as new is refused, and so is any downgrade.
3. `codesign` accepts the bundle against a Developer ID requirement pinned to our Apple team, and Gatekeeper accepts its notarization.

The bundle is unpacked next to the running app and verified there, so a failed check leaves the installed app untouched. Before the swap the app refuses to restart while a message is sending, an attachment is uploading or a draft cannot be saved. It then stops sync, closes every local database and exchanges the two bundles in one atomic rename. If the app runs from a translocated or read-only location it never asks for administrator rights; it points to the release page instead.

On Windows, choosing Install downloads `Thelemail_<version>_x64-setup.exe` and runs it only if the installer carries a minisign signature from the same release key, and its version resource names Thelemail with the announced version, newer than the running one. The app then stops sync, closes every local database and hands over to the installer, which updates the per-user install in place without asking for administrator rights and starts the new version. The installer is not Authenticode-signed yet, so the release key is the only signature checked.

The update channel is not TLS-pinned, because GitHub rotates its certificates. The trust comes from the signatures above, so whoever controls the network or the release host still cannot get code installed.

## Releases

A release is built from a `v*` tag. The macOS build is signed with a Developer ID certificate and notarized by Apple. The Windows installer is not Authenticode-signed yet, so Windows SmartScreen asks before its first run; check it against `SHA256SUMS` first. The build is reproducible in the sense that matters: the tag records the exact web client version the UI was built from, and `release-metadata.json` in each release names both commits.

Every release carries `SHA256SUMS`, a Sigstore signature over it, an SBOM, and build provenance:

```bash
shasum -a 256 -c SHA256SUMS

cosign verify-blob --bundle SHA256SUMS.sigstore.json \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity-regexp '^https://github\.com/thelemail/desktop-client/\.github/workflows/release\.yml@refs/tags/v.+$' \
  SHA256SUMS

gh attestation verify Thelemail_*.dmg \
  --repo thelemail/desktop-client \
  --signer-workflow thelemail/desktop-client/.github/workflows/release.yml

gh attestation verify Thelemail_*_x64-setup.exe \
  --repo thelemail/desktop-client \
  --signer-workflow thelemail/desktop-client/.github/workflows/release.yml
```

And that macOS agrees the build is signed and notarized:

```bash
spctl --assess --type open --context context:primary-signature -v Thelemail_*.dmg
```

## Security

See [SECURITY.md](SECURITY.md) for how to report a vulnerability.

## Licence

[GNU AGPL v3](LICENSE).
