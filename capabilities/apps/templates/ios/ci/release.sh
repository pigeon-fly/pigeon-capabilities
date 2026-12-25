#!/usr/bin/env bash
# One release of one space's app (docs/apps.md, "A release"): a Buildkite job on a Mac, at the
# commit the space's Worker chose. The job holds no secret of its own. Each call proves which
# build it is with a fresh identity token, and the Worker checks it against the build it made.
#
#   start     the settings, icon and project of this app, written over app/
#   (here)    the archive, built unsigned: no build phase runs while a key is on this machine
#   identity  the signing key, certificate and profile, once, into a temporary keychain
#   upload    the signed app; the Worker passes it to App Store Connect, whose key never comes here
#   fail      sent by the EXIT trap instead, with the step that failed
#
# The EXIT trap removes the keychain, the key, the profile and the work files. Tracing stays off:
# it would print the key.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../app"

: "${PIGEON_ORIGIN:?the build names no origin}" "${PIGEON_RELEASE:?the build names no release}"
if ! [[ $PIGEON_ORIGIN =~ ^https://[a-z0-9.-]+$ && $PIGEON_RELEASE =~ ^[A-Za-z0-9._-]+$ ]]; then
  echo "PIGEON_ORIGIN or PIGEON_RELEASE is not one a release has" >&2
  exit 2
fi
jobs=$PIGEON_ORIGIN/_pigeon/apps/job

work=$(mktemp -d)
keychain=$work/release.keychain-db
# Where Xcode looks for profiles, old and new.
profiles=(
  "$HOME/Library/MobileDevice/Provisioning Profiles"
  "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"
)
profile=
search=()
searching=
# The step under way, in words for the person: all that `fail` ever says.
step="the release did not start"

# call STEP ANSWER [curl's arguments]: one of the job's calls, its answer kept in ANSWER.
call() {
  local name=$1 answer=$2 token redact=()
  shift 2
  # The agent hides the token in the job's log through its job API. Without that API it refuses
  # to print one, unless told not to try; nothing here prints it either way.
  [ -n "${BUILDKITE_AGENT_JOB_API_SOCKET:-}" ] || redact=(--skip-redaction)
  token=$(buildkite-agent oidc request-token --audience "$jobs" --lifetime 300 \
    ${redact[@]+"${redact[@]}"}) || return 1
  # On stdin, so the token is on no command line.
  printf 'header = "Authorization: Bearer %s"\n' "$token" |
    curl --config - --proto '=https' -fsS --max-time 600 -X POST \
      -H "X-Pigeon-Release: $PIGEON_RELEASE" "$@" -o "$answer" "$jobs/$name"
}

cleanup() {
  local status=$? folder
  trap - EXIT
  set +e
  if [ -n "$searching" ]; then
    security list-keychains -d user -s ${search[@]+"${search[@]}"}
  fi
  security delete-keychain "$keychain" >/dev/null 2>&1
  if [ -n "$profile" ]; then
    for folder in "${profiles[@]}"; do
      rm -f "${folder:?}/${profile:?}.mobileprovision"
    done
  fi
  if [ "$status" -ne 0 ]; then
    echo "failed: $step" >&2
    printf '{"why":"%s"}' "$step" >"$work/why.json"
    call fail "$work/failed.json" -H 'Content-Type: application/json' \
      --data-binary "@$work/why.json" || echo "the Worker could not be told" >&2
  fi
  rm -rf "${work:?}" build/export
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# field KEY FILE: one value of a JSON answer; of a list, how many it holds.
field() { /usr/bin/plutil -extract "$1" raw -o - -- "$2"; }

# quiet LOG COMMAND...: a tool's output kept in a file, its end shown when it fails.
quiet() {
  local log=$1
  shift
  if ! "$@" >"$log" 2>&1; then
    tail -40 "$log"
    echo "--- errors ---"
    grep -E 'error:|\*\* .* FAILED \*\*' "$log" | sort -u | head -40 || true
    return 1
  fi
}

step="the start call was refused"
call start "$work/start.json" --data-binary ''
step="the app's files could not be written"
count=$(field files "$work/start.json")
for ((i = 0; i < count; i++)); do
  path=$(field "files.$i.path" "$work/start.json")
  if ! [[ $path =~ ^[A-Za-z0-9._/-]+$ ]] || [[ $path == /* || /$path/ == */../* ]]; then
    echo "refused a file outside app/" >&2
    exit 1
  fi
  mkdir -p "$(dirname "$path")"
  field "files.$i.base64" "$work/start.json" | base64 -D >"$path"
done
version=$(field version "$work/start.json")
number=$(field build_number "$work/start.json")
bundle=$(field bundle_id "$work/start.json")
echo "$bundle $version ($number)"

step="XcodeGen could not make the project"
# shellcheck source=capabilities/apps/templates/ios/ci/xcodegen.sh
. ../ci/xcodegen.sh "$work"
generate

step="the archive did not build"
rm -rf build
mkdir -p build
archive=build/Pigeon.xcarchive
app=$archive/Products/Applications/Pigeon.app
quiet build/archive.log xcodebuild archive \
  -project Pigeon.xcodeproj -scheme Pigeon -configuration Release \
  -destination 'generic/platform=iOS' -archivePath "$archive" \
  -derivedDataPath build/derived CODE_SIGNING_ALLOWED=NO
echo "archived"

step="the archive is not the app the release asked for"
info() { /usr/libexec/PlistBuddy -c "Print :$1" "$app/Info.plist"; }
built="$(info CFBundleIdentifier) $(info CFBundleShortVersionString) $(info CFBundleVersion)"
[ "$built" = "$bundle $version $number" ]

# An unsigned archive carries no entitlements, and the export keeps only those already in the
# app's signature. A signature without a key (`-`) puts them there.
step="the entitlements could not be added"
wanted=Support/Pigeon.entitlements
if [ -f "$wanted" ]; then
  codesign --force --sign - --entitlements "$wanted" "$app"
else
  codesign --force --sign - "$app"
fi

step="the identity call was refused"
call identity "$work/identity.json" --data-binary ''
step="the signing identity could not be installed"
team=$(field team_id "$work/identity.json")
uuid=$(field profile_uuid "$work/identity.json")
[[ $uuid =~ ^[A-Fa-f0-9-]+$ ]]
profile=$uuid
field private_key "$work/identity.json" >"$work/key.pem"
field certificate "$work/identity.json" | base64 -D >"$work/certificate.der"
field export_options "$work/identity.json" >"$work/export.plist"
for folder in "${profiles[@]}"; do
  mkdir -p "$folder"
  field profile "$work/identity.json" | base64 -D >"$folder/$profile.mobileprovision"
done
rm -f "$work/identity.json"

# The system's LibreSSL by its full path: a newer OpenSSL writes a .p12 `security` cannot read.
ssl=/usr/bin/openssl
password=$($ssl rand -hex 24)
$ssl x509 -inform DER -in "$work/certificate.der" -out "$work/certificate.pem"
P12_PASSWORD=$password $ssl pkcs12 -export -inkey "$work/key.pem" -in "$work/certificate.pem" \
  -out "$work/identity.p12" -passout env:P12_PASSWORD
rm -f "$work/key.pem"
while IFS= read -r line; do
  line=${line#*\"}
  search+=("${line%\"*}")
done < <(security list-keychains -d user)
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$work/identity.p12" -k "$keychain" -P "$password" \
  -T /usr/bin/codesign -T /usr/bin/security >/dev/null
rm -f "$work/identity.p12"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" \
  "$keychain" >/dev/null
searching=1
security list-keychains -d user -s "$keychain" ${search[@]+"${search[@]}"}

# Apple's intermediate, which a certificate needs to be valid: the Mac's own, or Apple's file if
# it leads to the root the system trusts.
if ! security find-certificate -c "Apple Worldwide Developer Relations Certification Authority" \
  >/dev/null 2>&1; then
  curl -fsSL --proto '=https' --retry 3 --max-time 60 -o "$work/wwdr.cer" \
    https://www.apple.com/certificateauthority/AppleWWDRCAG3.cer
  security verify-cert -c "$work/wwdr.cer" -p basic >/dev/null
  security import "$work/wwdr.cer" -k "$keychain" >/dev/null
fi

step="the app could not be signed"
quiet build/export.log xcodebuild -exportArchive \
  -archivePath "$archive" -exportPath build/export \
  -exportOptionsPlist "$work/export.plist" OTHER_CODE_SIGN_FLAGS="--keychain $keychain"

step="the signed app is not whole"
ipas=(build/export/*.ipa)
ipa=${ipas[0]}
[ -f "$ipa" ]
unzip -q "$ipa" 'Payload/*' -d "$work/signed"
signed=$work/signed/Payload/Pigeon.app
codesign --verify --strict "$signed"
codesign -dv --verbose=2 "$signed" >"$work/signature.txt" 2>&1
grep -E '^(Authority|TeamIdentifier)=' "$work/signature.txt"
grep -qx "TeamIdentifier=$team" "$work/signature.txt"
if [ -f "$wanted" ]; then
  step="the signed app lost an entitlement"
  codesign -d --entitlements - --xml "$signed" >"$work/entitlements.plist" 2>/dev/null
  for key in com.apple.developer.associated-domains aps-environment; do
    want=$(/usr/libexec/PlistBuddy -c "Print :$key" "$wanted" 2>/dev/null) || continue
    have=$(/usr/libexec/PlistBuddy -c "Print :$key" "$work/entitlements.plist")
    [ "$have" = "$want" ]
  done
fi

step="the app is larger than 32 MiB"
size=$(stat -f %z "$ipa")
[ "$size" -le $((32 * 1024 * 1024)) ]

step="the upload call was refused"
sum=$(shasum -a 256 "$ipa" | cut -d ' ' -f 1)
call upload "$work/upload.json" -H 'Content-Type: application/octet-stream' \
  -H "X-Pigeon-Sha256: $sum" --data-binary "@$ipa"
# Sent: from here nothing is a failed release.
step=
echo "$bundle $version ($number): $(field state "$work/upload.json" || echo sent), $size bytes"
