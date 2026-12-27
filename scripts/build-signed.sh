#!/usr/bin/env bash
#
# build-signed.sh — Build a Developer ID–signed, notarized, and stapled
#                   macOS DMG for Book Snapper.
#
# Pipeline
#   1. `tauri build` SIGNS the .app and .dmg with your Developer ID
#      certificate (hardened runtime + secure timestamp). We deliberately do
#      NOT hand Tauri any APPLE_API_* variables, so it skips notarization —
#      that means no .p8 file needs to live on disk.
#   2. This script notarizes + staples the .app and the .dmg separately using
#      a notarytool keychain profile (credentials live in the Keychain).
#      Tauri only ever notarizes the .app, never the .dmg, so we do the DMG.
#   3. Verifies signatures and stapled tickets.
#
# One-time setup
#   - "Developer ID Application" certificate in your login keychain.
#   - A notarytool credentials profile:
#       xcrun notarytool store-credentials booksnapper \
#         --key /path/to/AuthKey_XXXXXXXXXX.p8 \
#         --key-id YOUR_KEY_ID \
#         --issuer YOUR_ISSUER_UUID
#     (The .p8 can be deleted afterwards — the profile keeps the credentials.)
#
# Usage
#   ./scripts/build-signed.sh
#
# Environment overrides
#   SIGNING_IDENTITY  Developer ID identity name (default: Rajasekharan Vengalil)
#   NOTARY_PROFILE    notarytool keychain profile   (default: booksnapper)
#
set -euo pipefail

cd "$(dirname "$0")/.."

SIGNING_IDENTITY="${SIGNING_IDENTITY:-Developer ID Application: Rajasekharan Vengalil (YS286WB52M)}"
NOTARY_PROFILE="${NOTARY_PROFILE:-booksnapper}"

log() { printf '\n==> %s\n' "$*"; }
die() { printf '\nERROR: %s\n' "$*" >&2; exit 1; }

# --------------------------------------------------------------- preflight
log "Preflight checks"

# Capture then pattern-match (no `| grep -q`, which races under pipefail).
identities=$(security find-identity -v -p codesigning 2>/dev/null || true)
[[ "$identities" == *"$SIGNING_IDENTITY"* ]] \
  || die "Signing identity not found in keychain:
  $SIGNING_IDENTITY
Install the 'Developer ID Application' certificate first (see README)."
echo "  ✓ signing identity: $SIGNING_IDENTITY"

# notarytool reports a missing profile instantly and locally. Only hard-fail on
# that specific message, so a transient network blip doesn't block the build.
if ! hist=$(xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" 2>&1); then
  if [[ "$hist" == *"No Keychain password item found"* ]]; then
    die "notarytool profile '$NOTARY_PROFILE' not found. Create it with:
  xcrun notarytool store-credentials $NOTARY_PROFILE --key <AuthKey.p8> --key-id <KEY_ID> --issuer <ISSUER_UUID>"
  else
    echo "  ! notarytool pre-check inconclusive (network?): $hist"
  fi
else
  echo "  ✓ notarytool profile: $NOTARY_PROFILE"
fi

# ------------------------------------------------------------- build + sign
log "Building + signing (Tauri signs .app + .dmg; notarization happens below)"
APPLE_SIGNING_IDENTITY="$SIGNING_IDENTITY" npx tauri build

APP="src-tauri/target/release/bundle/macos/Book Snapper.app"
# Newest .dmg in the bundle dir (Tauri names it Book Snapper_<ver>_<arch>.dmg).
# shellcheck disable=SC2012  # Tauri-generated names contain no newlines, so ls|head is safe.
DMG=$(ls -t src-tauri/target/release/bundle/dmg/*.dmg 2>/dev/null | head -1 || true)
[ -d "$APP" ]                  || die "build did not produce $APP"
[ -n "$DMG" ] && [ -f "$DMG" ] || die "build did not produce a .dmg"

# Notarization requires the hardened runtime; fail fast if it's missing.
csinfo=$(codesign -dv --verbose=2 "$APP" 2>&1 || true)
[[ "$csinfo" == *"(runtime)"* ]] \
  || die "hardened runtime missing on the .app — notarization would be rejected.
Tauri should apply it automatically when signing with a Developer ID identity."
echo "  ✓ hardened runtime present"

# ---------------------------------------------------- notarize + staple .app
# notarytool won't accept a bare .app — it needs .zip / .pkg / .dmg. Zip the
# bundle with ditto (preserves xattrs), notarize the zip, then staple the
# ticket back onto the .app itself (a zip can't be stapled).
log "Notarizing + stapling the .app"
APP_ZIP_DIR=$(mktemp -d)
ditto -c -k --keepParent "$APP" "$APP_ZIP_DIR/Book Snapper.zip"
xcrun notarytool submit "$APP_ZIP_DIR/Book Snapper.zip" --keychain-profile "$NOTARY_PROFILE" --wait
rm -rf "$APP_ZIP_DIR"
xcrun stapler staple "$APP"

# --------------------------------------------------- notarize + staple .dmg
# Tauri signs the .dmg but never notarizes it, so do it here. Apple also
# issues a nested ticket for the .app inside the image — that is what lets
# the installed app pass Gatekeeper's online check.
log "Notarizing + stapling the .dmg"
xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
xcrun stapler staple "$DMG"

# ------------------------------------------------------------------ verify
log "Verifying signatures + stapled tickets"
codesign --verify --deep --strict --verbose=2 "$APP"
codesign --verify --verbose=2 "$DMG"
xcrun stapler validate "$APP"
xcrun stapler validate "$DMG"

log "All done. Distributable DMG:
  $DMG"