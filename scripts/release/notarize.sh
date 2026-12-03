#!/bin/sh
# Notarizes a Developer ID signed Parla.app or .dmg with Apple's notary
# service, then staples the ticket to it. Only in developer-id mode; any other
# PARLA_SIGNING_MODE is a no-op, so the release workflow runs it always.
#
# The release notarizes twice: the app (zipped, as notarytool cannot take a
# bundle) is notarized and stapled before the dmg is built, then the signed
# dmg is notarized and stapled. Notarizing only the dmg would cover the app
# inside it, but the ticket would then live on the dmg alone: the copy a user
# drags to Applications, or the in-app updater copies out of the image, would
# need an online check on first launch. Stapled, both open offline.
#
# The App Store Connect API key (NOTARY_KEY_P8, its contents) is written to a
# 0600 file in a private temporary directory removed on exit. The key, its id
# and the issuer are never printed: notarytool's output is shown with the id
# and issuer masked.
set -eu
set +x
umask 077

usage() {
  echo "usage: mise run release:notarize -- <Parla.app | .dmg>" >&2
  exit 2
}

target=""
for arg in "$@"; do
  case "$arg" in
    --) ;;
    -*) echo "unknown option: $arg" >&2; usage ;;
    *)
      if [ -z "$target" ]; then
        target=$arg
      else
        echo "unexpected argument: $arg" >&2
        usage
      fi
      ;;
  esac
done
[ -n "$target" ] || usage

: "${PARLA_SIGNING_MODE:?PARLA_SIGNING_MODE is required}"
case "$PARLA_SIGNING_MODE" in
  developer-id) ;;
  adhoc | self-signed)
    echo "notarize: skipped ($PARLA_SIGNING_MODE builds are not notarized)"
    exit 0
    ;;
  *) echo "invalid PARLA_SIGNING_MODE: $PARLA_SIGNING_MODE" >&2; exit 2 ;;
esac

missing=""
[ -n "${NOTARY_KEY_P8:-}" ] || missing="$missing NOTARY_KEY_P8"
[ -n "${NOTARY_KEY_ID:-}" ] || missing="$missing NOTARY_KEY_ID"
[ -n "${NOTARY_ISSUER:-}" ] || missing="$missing NOTARY_ISSUER"
if [ -n "$missing" ]; then
  printf 'notarize: missing:%s\n' "$missing" >&2
  exit 1
fi
# Known shapes only, so masking them below is a plain sed match.
case "$NOTARY_KEY_ID" in
  *[!A-Z0-9]* | "") echo "notarize: NOTARY_KEY_ID is not an App Store Connect key id" >&2; exit 1 ;;
esac
case "$NOTARY_ISSUER" in
  *[!0-9a-fA-F-]* | "") echo "notarize: NOTARY_ISSUER is not an issuer id (a UUID)" >&2; exit 1 ;;
esac

if [ -d "$target" ]; then
  kind="app"
elif [ -f "$target" ]; then
  kind="dmg"
else
  echo "notarize: not found: $target" >&2
  exit 1
fi

tmp_root=${RUNNER_TEMP:-${TMPDIR:-/tmp}}
work=$(mktemp -d "$tmp_root/parla-notary-key.XXXXXX")
cleanup() {
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

key="$work/AuthKey.p8"
printf '%s' "$NOTARY_KEY_P8" > "$key"
chmod 600 "$key"

mask() {
  sed -e "s/$NOTARY_KEY_ID/[key id]/g" -e "s/$NOTARY_ISSUER/[issuer]/g"
}

if [ "$kind" = app ]; then
  submission="$work/Parla.zip"
  ditto -c -k --keepParent "$target" "$submission"
else
  submission=$target
fi

echo "== notarize ${target##*/} =="
out="$work/submit.txt"
set +e
xcrun notarytool submit "$submission" --key "$key" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" \
  --wait --timeout 30m > "$out" 2>&1
submit_status=$?
set -e
mask < "$out"

id=$(sed -n 's/^[[:space:]]*id: \([0-9A-Za-z-]*\)[[:space:]]*$/\1/p' "$out" | head -n 1)
status=$(sed -n 's/^[[:space:]]*status: \(.*\)$/\1/p' "$out" | tail -n 1)

if [ "$submit_status" -ne 0 ] || [ "$status" != "Accepted" ]; then
  printf 'notarize: %s was not accepted (status: %s)\n' "${target##*/}" "${status:-unknown}" >&2
  if [ -n "$id" ]; then
    echo "== notary log $id ==" >&2
    xcrun notarytool log "$id" --key "$key" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" 2>&1 | mask >&2 || true
  fi
  exit 1
fi

xcrun stapler staple "$target"
xcrun stapler validate "$target"
echo "notarize: ${target##*/} notarized and stapled"
