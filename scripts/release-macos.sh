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

notarize() {
	xcrun notarytool submit "$1" \
		--key "$APPLE_API_KEY_PATH" \
		--key-id "$APPLE_API_KEY_ID" \
		--issuer "$APPLE_API_ISSUER" \
		--wait
}

require APPLE_SIGNING_IDENTITY
require APPLE_TEAM_ID
require APPLE_API_KEY_PATH
require APPLE_API_KEY_ID
require APPLE_API_ISSUER
require TAURI_SIGNING_PRIVATE_KEY
require TAURI_SIGNING_PRIVATE_KEY_PASSWORD
require APPLE_PROVISIONING_PROFILE_PATH
[[ "$APPLE_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] \
	|| { echo "release-macos: APPLE_TEAM_ID is not a team id" >&2; exit 1; }
export APPLE_TEAM_ID
signing_key="$TAURI_SIGNING_PRIVATE_KEY"
signing_password="$TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD

metadata="$(cargo metadata --no-deps --format-version 1 --locked)"
version="$(python3 -c "import json,sys;print(next(p['version'] for p in json.load(sys.stdin)['packages'] if p['name']=='thelemail'))" <<<"$metadata")"
target_dir="$(python3 -c "import json,sys;print(json.load(sys.stdin)['target_directory'])" <<<"$metadata")"
out="target/release"
dmg="$out/Thelemail_${version}_universal.dmg"
updater="$out/Thelemail_${version}_universal.app.tar.gz"
app_zip="$out/Thelemail_${version}_universal.app.zip"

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

cargo build --locked --release -p thelemail-release --features sign --bins
tools="$target_dir/release"

app="$(cargo xtask app --release --universal --signed | tail -n 1)"
[[ -d "$app" ]] || { echo "release-macos: no bundle at $app" >&2; exit 1; }

codesign --verify --deep --strict --verbose=2 "$app"
certificates="$(mktemp -d)"
codesign -d --extract-certificates="$certificates/certificate" "$app"
security cms -D -i "$app/Contents/embedded.provisionprofile" | python3 -c '
import plistlib, sys
profile = plistlib.loads(sys.stdin.buffer.read())
leaf = open(sys.argv[1], "rb").read()
if leaf not in profile["DeveloperCertificates"]:
    sys.exit("release-macos: the provisioning profile was not issued for the certificate that signed the app")
' "$certificates/certificate0"
rm -rf "$certificates"
requirement="=anchor apple generic and identifier \"com.thelemail.desktop\" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$APPLE_TEAM_ID\""
codesign --verify --deep --strict -R "$requirement" "$app" \
	|| { echo "release-macos: $app does not meet the updater's code requirement" >&2; exit 1; }
signed="$(codesign -d --entitlements - --xml "$app")"
for domain in "webcredentials:thelemail.com" "webcredentials:auth.thelemail.com" "applinks:app.thelemail.com"; do
	grep -q "$domain" <<<"$signed" \
		|| { echo "release-macos: $app is not signed with $domain" >&2; exit 1; }
done
for binary in "$app/Contents/MacOS/thelemail" "$app/Contents/MacOS/thelemail-preview"; do
	details="$(codesign -d --verbose=2 "$binary" 2>&1)"
	grep -q 'flags=.*runtime' <<<"$details" \
		|| { echo "release-macos: $binary is not signed with the hardened runtime" >&2; exit 1; }
done

mkdir -p "$out"
rm -f "$app_zip"
ditto -c -k --keepParent "$app" "$app_zip"
notarize "$app_zip"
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
notarize "$dmg"
staple "$dmg"
spctl --assess --type open --context context:primary-signature -vv "$dmg"

rm -f "$updater" "$updater.sig"
COPYFILE_DISABLE=1 tar -C "$(dirname "$app")" -czf "$updater" "$(basename "$app")"
TAURI_SIGNING_PRIVATE_KEY="$signing_key" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$signing_password" \
	"$tools/sign-update" "$updater"
"$tools/verify-update" "$updater" "$updater.sig"

shasum -a 256 "$dmg" | tee "$dmg.sha256"
echo "release-macos: $dmg"
echo "release-macos: $updater"
