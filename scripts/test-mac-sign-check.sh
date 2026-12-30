#!/usr/bin/env bash
# Tests scripts/mac-sign.sh and scripts/mac-sign-check.sh (D32, #148) on a
# small fixture app with a nested helper app and a loose helper binary.
#
# Real codesign, ad-hoc only (no certificate needed): mac-sign.sh signs every
# piece with the hardened runtime, strips nested entitlements and keeps the
# app's; the check refuses ad-hoc and unsigned nested code.
# Real codesign with two throwaway self-signed certificates in their own
# keychain (the self-signed mode): a release signed with one certificate
# and App/SelfSigned.entitlements passes; nested code signed by the other
# certificate, a forbidden entitlement next to the library-validation one,
# entitlements other than the file's, no timestamp, ad-hoc code and an
# entitlements file that holds more fail. Nothing touches the login keychain.
# A stand-in codesign: a Developer ID release passes the check, and each way
# a release can go wrong fails it (another team, a code-injection
# entitlement, no timestamp, no hardened runtime, a development certificate,
# a requirement without the team, a bundle that doesn't verify). A real
# Developer ID signature needs the maintainer's certificate, so the passing
# case can't use real codesign here.
#
# Usage: scripts/test-mac-sign-check.sh   (macOS with Xcode's command-line tools)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
sign="$root/scripts/mac-sign.sh"
check="$root/scripts/mac-sign-check.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-sign-test.XXXXXX")
keychain="$work/test.keychain-db"
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT
team=ABCDE12345
passed=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { passed=$((passed + 1)); echo "ok   $*"; }

printf 'int main(void) { return 0; }\n' | clang -x c - -o "$work/bin"
plist() { # <path> <executable> <identifier>
    cat > "$1" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>$2</string>
<key>CFBundleIdentifier</key><string>$3</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
EOF
}
entitlements() { # <path> <key>...
    { echo '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>'
      for key in "${@:2}"; do echo "<key>$key</key><true/>"; done
      echo '</dict></plist>'; } > "$1"
}
fixture() { # <dir> → <dir>/Fixture.app, unsigned
    local app="$1/Fixture.app" helper="$1/Fixture.app/Contents/Helpers/Helper.app"
    mkdir -p "$app/Contents/MacOS" "$helper/Contents/MacOS"
    plist "$app/Contents/Info.plist" Fixture app.example.fixture
    plist "$helper/Contents/Info.plist" Helper app.example.fixture.helper
    cp "$work/bin" "$app/Contents/MacOS/Fixture"
    cp "$work/bin" "$app/Contents/MacOS/fixture-tool"
    cp "$work/bin" "$helper/Contents/MacOS/Helper"
}
expect_fail() { # <case> <expected message> <check args...>
    local name=$1 message=$2 out
    shift 2
    if out=$("$check" "$@" 2>&1); then
        fail "$name: the check passed"
    fi
    grep -Fq -- "$message" <<< "$out" || { echo "$out" >&2; fail "$name: no '$message'"; }
    ok "$name"
}

echo "== mac-sign.sh, ad-hoc"
fixture "$work/real"
app="$work/real/Fixture.app"
entitlements "$work/app.entitlements" com.apple.security.network.client
entitlements "$work/nested.entitlements" com.apple.security.cs.disable-library-validation
codesign -s - -f --entitlements "$work/nested.entitlements" "$app/Contents/MacOS/fixture-tool" 2>/dev/null
codesign -s - -f --entitlements "$work/nested.entitlements" "$app/Contents/Helpers/Helper.app" 2>/dev/null
codesign -s - -f --entitlements "$work/app.entitlements" "$app" 2>/dev/null
"$sign" "$app" - >/dev/null 2>&1 || fail "mac-sign.sh failed"
codesign --verify --deep --strict "$app" || fail "the signed fixture doesn't verify"
for item in "$app" "$app/Contents/MacOS/fixture-tool" "$app/Contents/Helpers/Helper.app" \
        "$app/Contents/Helpers/Helper.app/Contents/MacOS/Helper"; do
    info=$(codesign -dv "$item" 2>&1)
    grep -Eq 'flags=0x[0-9a-f]+\([^)]*runtime' <<< "$info" \
        || fail "no hardened runtime on ${item#"$work"/}"
done
ok "every piece has the hardened runtime"
for item in "$app/Contents/MacOS/fixture-tool" "$app/Contents/Helpers/Helper.app"; do
    ents=$(codesign -d --entitlements - --xml "$item" 2>/dev/null || true)
    if grep -q disable-library-validation <<< "$ents"; then
        fail "nested entitlements kept on ${item#"$work"/}"
    fi
done
ok "nested entitlements are dropped"
ents=$(codesign -d --entitlements - --xml "$app" 2>/dev/null || true)
grep -q network.client <<< "$ents" || fail "the app lost its entitlements"
ok "the app keeps its own entitlements"

echo "== mac-sign-check.sh, real codesign"
expect_fail "ad-hoc is refused" "the app: signed ad-hoc" "$app" "$team"
expect_fail "no team is refused" "team none, expected $team" "$app" "$team"
cp "$work/bin" "$app/Contents/MacOS/fixture-tool"
expect_fail "unsigned nested code is refused" "MacOS/fixture-tool: not signed" "$app" "$team"
expect_fail "a modified bundle is refused" "doesn't verify" "$app" "$team"
if "$check" "$app" not-a-team >/dev/null 2>&1; then fail "a bogus team id was accepted"; fi
ok "a bogus team id is a usage error"

echo "== mac-sign-check.sh, self-signed, real codesign"
openssl=$("$root/scripts/update-key.sh" openssl)
keychain_password=$("$openssl" rand -hex 16)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
certificate() { # <name> -> SHA-1 of a throwaway code-signing certificate
    "$openssl" req -x509 -newkey rsa:2048 -sha256 -days 2 -nodes -subj "/CN=Aitvaras sign test $1" \
        -keyout "$work/$1.key" -out "$work/$1.crt" \
        -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
        -addext "basicConstraints=critical,CA:false" 2>/dev/null
    "$openssl" pkcs12 -export -legacy -inkey "$work/$1.key" -in "$work/$1.crt" -out "$work/$1.p12" \
        -passout pass:test 2>/dev/null
    security import "$work/$1.p12" -k "$keychain" -P test -f pkcs12 -T /usr/bin/codesign >/dev/null
    rm "$work/$1.key" "$work/$1.p12"
    "$openssl" x509 -in "$work/$1.crt" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
}
cert_a=$(certificate A)
cert_b=$(certificate B)
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain" >/dev/null 2>&1
self_ents="$root/apps/macos/App/SelfSigned.entitlements"
selfsign() { # <cert> <path> [codesign option...]
    local cert=$1 path=$2
    shift 2
    codesign --force --sign "$cert" --keychain "$keychain" --options runtime --timestamp "$@" "$path" 2>/dev/null
}
self_release() { # a fresh fixture signed like a self-signed release
    rm -rf "$work/self"
    mkdir -p "$work/self"
    fixture "$work/self"
    app="$work/self/Fixture.app"
    codesign -s - -f --entitlements "$self_ents" "$app" 2>/dev/null
    "$sign" "$app" "$cert_a" --keychain "$keychain" >/dev/null 2>&1 || fail "mac-sign.sh with a certificate failed"
}
reseal() { selfsign "$cert_a" "$app" --preserve-metadata=entitlements; }

self_release
out=$("$check" "$app" --self-signed "$cert_a" "$self_ents" 2>&1) || { echo "$out" >&2; fail "a good self-signed release was refused"; }
grep -q '✓ 5 signed items' <<< "$out" || { echo "$out" >&2; fail "not every item was checked"; }
ok "a self-signed release of one certificate passes (5 items)"
lowercase=$(tr 'A-F' 'a-f' <<< "$cert_a")
"$check" "$app" --self-signed "$lowercase" "$self_ents" >/dev/null 2>&1 || fail "a lowercase SHA-1 was refused"
colons=$(sed 's/../&:/g; s/:$//' <<< "$lowercase")
"$check" "$app" --self-signed "$colons" "$self_ents" >/dev/null 2>&1 || fail "a SHA-1 with colons was refused"
ok "the certificate's SHA-1 is matched in either case, with or without colons"
expect_fail "another expected certificate is refused" "expected $cert_b" "$app" --self-signed "$cert_b" "$self_ents"

self_release
selfsign "$cert_b" "$app/Contents/MacOS/fixture-tool"; reseal
expect_fail "nested code signed by another certificate is refused" \
    "MacOS/fixture-tool: signed with certificate $cert_b" "$app" --self-signed "$cert_a" "$self_ents"
self_release
selfsign "$cert_b" "$app/Contents/Helpers/Helper.app"; reseal
expect_fail "a nested app signed by another certificate is refused" \
    "Contents/Helpers/Helper.app: signed with certificate $cert_b" "$app" --self-signed "$cert_a" "$self_ents"

entitlements "$work/dyld.entitlements" com.apple.security.cs.disable-library-validation \
    com.apple.security.cs.allow-dyld-environment-variables
self_release; selfsign "$cert_a" "$app" --entitlements "$work/dyld.entitlements"
expect_fail "allow-dyld-environment-variables next to library validation is refused" \
    "the app: entitlement com.apple.security.cs.allow-dyld-environment-variables" "$app" --self-signed "$cert_a" "$self_ents"
entitlements "$work/debug.entitlements" com.apple.security.cs.disable-library-validation com.apple.security.get-task-allow
self_release; selfsign "$cert_a" "$app" --entitlements "$work/debug.entitlements"
expect_fail "get-task-allow in a self-signed build is refused" \
    "the app: entitlement com.apple.security.get-task-allow" "$app" --self-signed "$cert_a" "$self_ents"
entitlements "$work/validation.entitlements" com.apple.security.cs.disable-library-validation
if "$check" "$app" --self-signed "$cert_a" "$work/validation.entitlements" >/dev/null 2>&1; then
    fail "an entitlements file without the microphone was accepted"
fi
ok "an entitlements file without the microphone is a usage error"
entitlements "$work/other.entitlements" com.apple.security.network.client
self_release; selfsign "$cert_a" "$app/Contents/MacOS/fixture-tool" --entitlements "$work/other.entitlements"; reseal
expect_fail "entitlements other than the self-signed file's are refused" \
    "fixture-tool: entitlements other than the self-signed file's" "$app" --self-signed "$cert_a" "$self_ents"
self_release; selfsign "$cert_a" "$app/Contents/MacOS/fixture-tool" --timestamp=none; reseal
expect_fail "a self-signed piece without a secure timestamp is refused" \
    "fixture-tool: no secure timestamp" "$app" --self-signed "$cert_a" "$self_ents"
self_release; codesign -f -s - -o runtime "$app/Contents/MacOS/fixture-tool" 2>/dev/null; reseal
expect_fail "ad-hoc nested code in a self-signed build is refused" \
    "fixture-tool: signed ad-hoc" "$app" --self-signed "$cert_a" "$self_ents"
self_release; selfsign "$cert_a" "$app" --preserve-metadata=entitlements -r='designated => identifier "app.example.fixture"'
expect_fail "a requirement that doesn't name the certificate is refused" \
    "doesn't name certificate $cert_a" "$app" --self-signed "$cert_a" "$self_ents"
self_release
if "$check" "$app" --self-signed "$cert_a" "$work/debug.entitlements" >/dev/null 2>&1; then
    fail "an entitlements file with more than library validation was accepted"
fi
ok "an entitlements file with more than library validation is a usage error"
self_release
expect_fail "the Developer ID mode refuses a self-signed build" \
    "not signed with a Developer ID Application certificate" "$app" "$team"
expect_fail "the Developer ID mode refuses library validation off" \
    "the app: entitlement com.apple.security.cs.disable-library-validation" "$app" "$team"

echo "== mac-sign-check.sh, stand-in codesign"
stub="$work/stub"
mkdir -p "$stub/bin"
cat > "$stub/bin/codesign" <<'EOF'
#!/usr/bin/env bash
# Answers from files in $STUB, keyed by the item's name.
item=${!#}; name=$(basename "$item")
case " $* " in
    *" --verify "*) exit "$(cat "$STUB/verify" 2>/dev/null || echo 0)" ;;
    *" --entitlements "*) cat "$STUB/$name.ent" 2>/dev/null; exit 0 ;;
    *" -r- "*) cat "$STUB/requirement" >&2; exit 0 ;;
esac
[ -e "$STUB/$name.unsigned" ] && { echo "$item: code object is not signed at all" >&2; exit 1; }
if [ -e "$STUB/$name.dv" ]; then cat "$STUB/$name.dv" >&2; else cat "$STUB/default.dv" >&2; fi
EOF
chmod +x "$stub/bin/codesign"
fixture "$stub"
app="$stub/Fixture.app"
release() { # default answers: a good Developer ID release
    rm -f "$stub"/*.dv "$stub"/*.ent "$stub"/*.unsigned "$stub/verify"
    cat > "$stub/default.dv" <<EOF
Identifier=app.example.fixture
CodeDirectory v=20500 size=600 flags=0x10000(runtime) hashes=10+7 location=embedded
Authority=Developer ID Application: Example Person ($team)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
Timestamp=21 Dec 2026 at 10:00:00
TeamIdentifier=$team
EOF
    cat > "$stub/requirement" <<EOF
designated => identifier "app.example.fixture" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = $team
EOF
}
run_stub() { PATH="$stub/bin:$PATH" STUB="$stub" "$@"; }

release
out=$(run_stub "$check" "$app" "$team" 2>&1) || { echo "$out" >&2; fail "a good release was refused"; }
grep -q '✓ 5 signed items' <<< "$out" || { echo "$out" >&2; fail "not every item was checked"; }
ok "a Developer ID release of one team passes (5 items)"

release; sed "s/$team/ZYXWV98765/" "$stub/default.dv" > "$stub/Helper.app.dv"
run_stub expect_fail "nested code of another team is refused" \
    "Contents/Helpers/Helper.app: team ZYXWV98765, expected $team" "$app" "$team"
release; entitlements "$stub/fixture-tool.ent" com.apple.security.cs.disable-library-validation
run_stub expect_fail "disable-library-validation is refused" \
    "fixture-tool: entitlement com.apple.security.cs.disable-library-validation" "$app" "$team"
release; entitlements "$stub/Fixture.app.ent" com.apple.security.cs.allow-dyld-environment-variables
run_stub expect_fail "allow-dyld-environment-variables is refused" \
    "the app: entitlement com.apple.security.cs.allow-dyld-environment-variables" "$app" "$team"
release; entitlements "$stub/Fixture.ent" com.apple.security.get-task-allow
run_stub expect_fail "get-task-allow is refused" \
    "MacOS/Fixture: entitlement com.apple.security.get-task-allow" "$app" "$team"
release; sed 's/^Timestamp=.*/Signed Time=21 Dec 2026 at 10:00:00/' "$stub/default.dv" > "$stub/Helper.dv"
run_stub expect_fail "a signature without a secure timestamp is refused" \
    "Helper.app/Contents/MacOS/Helper: no secure timestamp" "$app" "$team"
release; sed 's/flags=0x10000(runtime)/flags=0x0(none)/' "$stub/default.dv" > "$stub/fixture-tool.dv"
run_stub expect_fail "code without the hardened runtime is refused" \
    "fixture-tool: no hardened runtime" "$app" "$team"
release; sed 's/Developer ID Application:/Apple Development:/' "$stub/default.dv" > "$stub/Fixture.app.dv"
run_stub expect_fail "a development certificate is refused" \
    "the app: not signed with a Developer ID Application certificate" "$app" "$team"
release; touch "$stub/fixture-tool.unsigned"
run_stub expect_fail "unsigned nested code is refused" "fixture-tool: not signed" "$app" "$team"
release; sed "s/ and certificate leaf\[subject.OU\] = $team//" "$stub/requirement" > "$stub/r" && mv "$stub/r" "$stub/requirement"
run_stub expect_fail "a requirement without the team is refused" \
    "doesn't name team $team" "$app" "$team"
release; sed 's/ and anchor apple generic//' "$stub/requirement" > "$stub/r" && mv "$stub/r" "$stub/requirement"
run_stub expect_fail "a requirement without Apple's anchor is refused" \
    "doesn't name Apple's anchor" "$app" "$team"
release; echo 1 > "$stub/verify"
run_stub expect_fail "a bundle that doesn't verify is refused" "doesn't verify" "$app" "$team"
release
run_stub expect_fail "the wrong expected team is refused" "expected ZYXWV98765" "$app" ZYXWV98765

echo "== make app-mac"
# A local build with a real identity shares the release's designated
# requirement, so it must not be debuggable (no get-task-allow).
signed=$(make -s -n -C "$root" app-mac MAC_SIGN="Developer ID Application: Example Person ($team)" 2>/dev/null)
grep -q "AITVARAS_SIGN_IDENTITY=\"Developer ID Application: Example Person ($team)\"" <<< "$signed" \
    || fail "make app-mac doesn't sign with MAC_SIGN"
grep -q 'CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO' <<< "$signed" \
    || fail "a Developer ID build of make app-mac gets get-task-allow"
ok "a Developer ID build of make app-mac isn't debuggable"
grep -q 'SelfSigned.entitlements' <<< "$signed" && fail "a Developer ID build of make app-mac turns library validation off"
ok "a Developer ID build of make app-mac keeps library validation"
selfsigned=$(make -s -n -C "$root" app-mac MAC_SIGN="Aitvaras Release" 2>/dev/null)
grep -q 'AITVARAS_SIGN_IDENTITY="Aitvaras Release"' <<< "$selfsigned" \
    && grep -q 'AITVARAS_ENTITLEMENTS=App/SelfSigned.entitlements' <<< "$selfsigned" \
    && grep -q 'CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO' <<< "$selfsigned" \
    || fail "a self-signed build of make app-mac isn't signed like a self-signed release"
ok "a self-signed build of make app-mac uses the self-signed entitlements, not get-task-allow"
hash=$(make -s -n -C "$root" app-mac MAC_SIGN="$cert_a" 2>/dev/null)
grep -q 'AITVARAS_ENTITLEMENTS' <<< "$hash" && fail "an identity given by its SHA-1 turns library validation off"
ok "only \"Aitvaras Release\" by name gets the self-signed entitlements"
# The default identity, with a stand-in security(1) listing what's in the
# Keychain: the Developer ID is used on its own, the self-signed
# certificate never is.
mkdir -p "$work/keychain-stub"
cat > "$work/keychain-stub/security" <<'EOF2'
#!/usr/bin/env bash
case " $* " in
    *" -v "*) [ -n "${STUB_DEVELOPER_ID:-}" ] && printf '  1) %s "%s"\n     1 valid identities found\n' "$(printf 'D%.0s' {1..40})" "$STUB_DEVELOPER_ID" ;;
    *) printf '  1) %s "Aitvaras Release" (CSSMERR_TP_NOT_TRUSTED)\n     1 identities found\n' "$(printf 'A%.0s' {1..40})" ;;
esac
exit 0
EOF2
chmod +x "$work/keychain-stub/security"
default=$(PATH="$work/keychain-stub:$PATH" make -s -n -C "$root" app-mac 2>/dev/null)
grep -q AITVARAS_SIGN_IDENTITY <<< "$default" && fail "make app-mac signs with the self-signed certificate on its own"
ok "make app-mac doesn't pick the self-signed certificate on its own"
default=$(PATH="$work/keychain-stub:$PATH" STUB_DEVELOPER_ID="Developer ID Application: Example Person ($team)" \
    make -s -n -C "$root" app-mac 2>/dev/null)
grep -q "AITVARAS_SIGN_IDENTITY=\"Developer ID Application: Example Person ($team)\"" <<< "$default" \
    || fail "make app-mac doesn't pick the Developer ID on its own"
grep -q AITVARAS_ENTITLEMENTS <<< "$default" && fail "the default Developer ID build turns library validation off"
ok "make app-mac picks the Developer ID on its own, library validation on"
adhoc=$(make -s -n -C "$root" app-mac MAC_SIGN=- 2>/dev/null)
grep -q AITVARAS_SIGN_IDENTITY <<< "$adhoc" && fail "MAC_SIGN=- still signs with an identity"
ok "MAC_SIGN=- builds ad-hoc"

echo
echo "all $passed signing checks passed"
