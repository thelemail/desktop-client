#!/bin/bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

require() {
	if [[ -z "${!1:-}" ]]; then
		echo "release-windows: $1 is not set" >&2
		exit 1
	fi
}

require TAURI_SIGNING_PRIVATE_KEY
require TAURI_SIGNING_PRIVATE_KEY_PASSWORD
signing_key="$TAURI_SIGNING_PRIVATE_KEY"
signing_password="$TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD

python="$(command -v python3 || command -v python)"
metadata="$(cargo metadata --no-deps --format-version 1 --locked)"
version="$("$python" -c "import json,sys;print(next(p['version'] for p in json.load(sys.stdin)['packages'] if p['name']=='thelemail'))" <<<"$metadata")"
target_dir="$("$python" -c "import json,sys;print(json.load(sys.stdin)['target_directory'])" <<<"$metadata")"

cargo build --locked --release -p thelemail-release --features sign --bins
tools="$target_dir/release"

installer="$(cargo xtask installer --release | tail -n 1 | tr -d '\r')"
installer="$(cygpath -u "$installer" 2>/dev/null || echo "$installer")"
[[ -f "$installer" ]] || { echo "release-windows: no installer at $installer" >&2; exit 1; }
[[ "$(basename "$installer")" == "Thelemail_${version}_x64-setup.exe" ]] \
	|| { echo "release-windows: unexpected installer name $(basename "$installer")" >&2; exit 1; }

rm -f "$installer.sig"
TAURI_SIGNING_PRIVATE_KEY="$signing_key" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$signing_password" \
	"$tools/sign-update" "$installer"
"$tools/verify-update" "$installer" "$installer.sig"

sha256sum "$installer" | tee "$installer.sha256"
echo "release-windows: $installer"
