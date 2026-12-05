#!/bin/bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

require() {
	if [[ -z "${!1:-}" ]]; then
		echo "release-macos: $1 is not set — source the signing env from the deploy repo" >&2
		exit 1
	fi
}

staple() {
	local attempt
	for attempt in 1 2 3 4 5; do
		xcrun stapler staple "$1" && return 0
		(( attempt < 5 )) && sleep $((attempt * 30))
	done
	return 1
}

require APPLE_SIGNING_IDENTITY
require APPLE_TEAM_ID
require APPLE_API_KEY_PATH
require APPLE_API_KEY_ID
require APPLE_API_ISSUER
require TAURI_SIGNING_PRIVATE_KEY
require TAURI_SIGNING_PRIVATE_KEY_PASSWORD
require APPLE_PROVISIONING_PROFILE_PATH
export APPLE_TEAM_ID
signing_key="$TAURI_SIGNING_PRIVATE_KEY"
signing_password="$TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD

app="target/universal-apple-darwin/release/bundle/macos/Thelemail.app"
version="$(python3 -c "import json;print(json.load(open('src-tauri/tauri.conf.json'))['version'])")"
dmg="target/release/Thelemail_${version}_universal.dmg"
updater="target/release/Thelemail_${version}_universal.app.tar.gz"
app_zip="target/release/Thelemail_${version}_universal.app.zip"

python3 -c "import json,sys;sys.exit(0 if json.load(open('src-tauri/tauri.conf.json'))['plugins']['updater']['pubkey'].strip() else 1)" \
	|| { echo "release-macos: plugins.updater.pubkey is empty in tauri.conf.json" >&2; exit 1; }

[[ -f "$APPLE_API_KEY_PATH" ]] || { echo "release-macos: no key at $APPLE_API_KEY_PATH" >&2; exit 1; }

entitlements="app/macos/thelemail.entitlements"
[[ -f "$APPLE_PROVISIONING_PROFILE_PATH" ]] \
	|| { echo "release-macos: no provisioning profile at $APPLE_PROVISIONING_PROFILE_PATH" >&2; exit 1; }
security cms -D -i "$APPLE_PROVISIONING_PROFILE_PATH" | python3 -c '
import plistlib, sys
granted = plistlib.loads(sys.stdin.buffer.read())["Entitlements"]
wanted = plistlib.load(open(sys.argv[1], "rb"))
key = "com.apple.application-identifier"
missing = [name for name in wanted if name not in granted]
if missing:
    sys.exit("release-macos: the provisioning profile does not grant " + ", ".join(missing))
if granted[key] != wanted[key]:
    sys.exit("release-macos: the provisioning profile is for " + granted[key] + ", not " + wanted[key])
' "$entitlements"

THELEMAIL_RELEASE=1 node scripts/build-frontend.mjs
npx --yes "@tauri-apps/cli@${TAURI_CLI_VERSION:-2.12.4}" build --target universal-apple-darwin

binary="$app/Contents/MacOS/thelemail-desktop"
archs="$(lipo -archs "$binary")"
[[ "$archs" == *arm64* && "$archs" == *x86_64* ]] \
	|| { echo "release-macos: $binary is not universal ($archs)" >&2; exit 1; }
if grep -qa ThelemailTestkit "$binary"; then
	echo "release-macos: the binary carries the trust testkit" >&2
	exit 1
fi

mkdir -p target/release
cp "$APPLE_PROVISIONING_PROFILE_PATH" "$app/Contents/embedded.provisionprofile"
codesign --force --options runtime --timestamp \
	--entitlements "$entitlements" \
	--sign "$APPLE_SIGNING_IDENTITY" \
	"$app"

codesign --verify --strict --verbose=2 "$app"
signed="$(codesign -d --entitlements - --xml "$app")"
for domain in "webcredentials:thelemail.com" "applinks:app.thelemail.com"; do
	grep -q "$domain" <<<"$signed" \
		|| { echo "release-macos: $app is not signed with $domain" >&2; exit 1; }
done

rm -f "$app_zip"
ditto -c -k --keepParent "$app" "$app_zip"
xcrun notarytool submit "$app_zip" \
	--key "$APPLE_API_KEY_PATH" \
	--key-id "$APPLE_API_KEY_ID" \
	--issuer "$APPLE_API_ISSUER" \
	--wait
rm -f "$app_zip"
staple "$app"
spctl --assess --type execute -vv "$app"

staging="$(mktemp -d)"
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
rm -f "$dmg"
hdiutil create -volname Thelemail -srcfolder "$staging" -ov -format UDZO "$dmg"
rm -rf "$staging"

codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$dmg"

xcrun notarytool submit "$dmg" \
	--key "$APPLE_API_KEY_PATH" \
	--key-id "$APPLE_API_KEY_ID" \
	--issuer "$APPLE_API_ISSUER" \
	--wait

staple "$dmg"
spctl --assess --type open --context context:primary-signature -vv "$dmg"

rm -f "$updater" "$updater.sig"
COPYFILE_DISABLE=1 tar -C "$(dirname "$app")" -czf "$updater" "$(basename "$app")"
TAURI_SIGNING_PRIVATE_KEY="$signing_key" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$signing_password" \
	npx --yes "@tauri-apps/cli@${TAURI_CLI_VERSION:-2.12.4}" signer sign "$updater"
cargo run --quiet --release -p thelemail-release --bin verify-update -- \
	src-tauri/tauri.conf.json "$updater" "$updater.sig"

shasum -a 256 "$dmg" | tee "$dmg.sha256"
echo "release-macos: $dmg"
echo "release-macos: $updater"
