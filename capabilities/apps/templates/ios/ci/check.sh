#!/usr/bin/env bash
# Builds the shell with the checked-in example settings, unsigned, runs its tests on an iPhone
# simulator, then installs and opens the app and keeps pictures of it. Everything it makes is
# under app/build/ (pictures in app/build/screenshots/). Needs a Mac with Xcode 26.
set -euo pipefail
cd "$(dirname "$0")/../app"

work=$(mktemp -d)
booted=
cleanup() {
  if [ -n "$booted" ]; then xcrun simctl shutdown "$booted" >/dev/null 2>&1 || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

# shellcheck source=capabilities/apps/templates/ios/ci/xcodegen.sh
. ../ci/xcodegen.sh "$work"
generate
rm -rf build
mkdir -p build/screenshots

# Runs xcodebuild into a log. On a failure, prints the errors last, where a job's page opens.
xcode() {
  local name=$1
  shift
  if ! xcodebuild "$@" \
    -project Pigeon.xcodeproj -scheme Pigeon -derivedDataPath build/derived \
    CODE_SIGNING_ALLOWED=NO >"build/$name.log" 2>&1; then
    tail -40 "build/$name.log"
    echo "--- $name: errors ---"
    grep -E 'error:|\*\* .* FAILED \*\*|Testing failed' "build/$name.log" | sort -u | head -80 || true
    exit 1
  fi
}

xcode build build-for-testing -destination 'generic/platform=iOS Simulator'
echo "built"
# The app's own warnings, for the log.
grep -E '/app/Pigeon.*warning:' build/build.log | sort -u | head -40 || true

# The newest iPhone simulator there is.
sim=$(xcrun simctl list devices available | grep -E '^ +iPhone' | tail -1 |
  grep -oE '[0-9A-F]{8}-[0-9A-F-]{27}' || true)
if [ -z "$sim" ]; then
  echo "no iPhone simulator here" >&2
  if [ -n "${CI:-}" ]; then exit 1; fi
  echo "the tests are compiled, not run"
  exit 0
fi

# Started here, so stopped here; one a person already had open stays open.
case $(xcrun simctl list devices | grep "$sim") in
  *Booted*) ;;
  *) booted=$sim ;;
esac
xcrun simctl bootstatus "$sim" -b >/dev/null

xcode test test-without-building -destination "id=$sim" -resultBundlePath build/tests.xcresult
grep -E 'Executed [0-9]+ test' build/test.log | tail -1 || true
xcrun xcresulttool export attachments --path build/tests.xcresult \
  --output-path build/screenshots/tests >/dev/null 2>&1 || true

# The app itself: it opens, stays open, and is pictured light, dark and at the largest text size.
app=build/derived/Build/Products/Debug-iphonesimulator/Pigeon.app
bundle=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")
xcrun simctl install "$sim" "$app"
picture() { # picture NAME APPEARANCE TEXT_SIZE
  local pid
  xcrun simctl ui "$sim" appearance "$2"
  xcrun simctl ui "$sim" content_size "$3"
  pid=$(xcrun simctl launch --terminate-running-process "$sim" "$bundle" | awk '{print $NF}')
  sleep 8
  # A simulator's processes are this machine's.
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "the app stopped right after it opened" >&2
    exit 1
  fi
  xcrun simctl io "$sim" screenshot "build/screenshots/$1.png" >/dev/null 2>&1
}
picture light light large
picture dark dark large
picture largest-text light accessibility-extra-extra-extra-large
xcrun simctl ui "$sim" content_size large
xcrun simctl ui "$sim" appearance light
xcrun simctl terminate "$sim" "$bundle" || true
ls build/screenshots
echo "passed"
