# shellcheck shell=bash
# Sourced by check.sh and release.sh: sets `xcodegen` to the pinned XcodeGen, checked by its
# SHA-256 before it runs. It is kept under $1, a temporary folder the caller removes.
XCODEGEN_VERSION=2.44.1
XCODEGEN_SHA256=a2e905fb68446e9bb4008cdfe2e13e3f176d0cbcca828b71770f8e53fca91b73

curl -fsSL --retry 3 --max-time 120 -o "$1/xcodegen.zip" \
  "https://github.com/yonaskolb/XcodeGen/releases/download/$XCODEGEN_VERSION/xcodegen.zip"
echo "$XCODEGEN_SHA256  $1/xcodegen.zip" | shasum -a 256 -c - >/dev/null
unzip -q "$1/xcodegen.zip" -d "$1"
xcodegen="$1/xcodegen/bin/xcodegen"

# The project, from project.yml. Without the environment's variables, so a `${NAME}` in the spec
# is never filled from this machine.
generate() {
  # Read whole, then cut: xcodebuild crashes when `head` closes the pipe on it.
  local xcode
  xcode=$(xcodebuild -version)
  echo "${xcode%%$'\n'*}, XcodeGen $XCODEGEN_VERSION"
  "$xcodegen" generate --quiet --no-env
}
