#!/usr/bin/env bash
# Regression tests for the Keychain checks in scripts/check-rules.sh: each
# planted test that could reach the user's Keychain must fail the check, and
# the safe shapes this repository uses must pass. Every case runs in a
# throwaway detached worktree of HEAD, so this checkout is never changed.
# Runs in CI next to the workflow checker's tests.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

tmp=$(mktemp -d)
tree="$tmp/tree"
cleanup() {
    git worktree remove --force "$tree" > /dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT
git worktree add --detach -q "$tree" HEAD
# The checks under test come from this checkout, uncommitted edits included.
cp scripts/check-rules.sh "$tree/scripts/check-rules.sh"
FAILED=0

# expect <pass|fail> <description> <file>  (file text on stdin)
expect() {
    local want=$1 what=$2 file=$3 got
    mkdir -p "$tree/$(dirname "$file")"
    cat > "$tree/$file"
    if (cd "$tree" && scripts/check-rules.sh --base HEAD) > /dev/null 2>&1; then got=pass; else got=fail; fi
    rm -f "$tree/$file"
    if [[ "$got" == "$want" ]]; then
        echo "  ok    $what"
    else
        echo "  WRONG $what (expected $want, got $got)" >&2
        FAILED=1
    fi
}

echo "Keychain checks"
expect pass "a security call in a comment" scripts/test-zz.sh <<< '# security import a.p12'
expect pass "a security call on the test's own keychain" scripts/test-zz.sh <<< 'security unlock-keychain -p "$keychain_password" "$keychain"'
expect pass "reading the search list" scripts/test-zz.sh <<< 'search_list=$(security list-keychains -d user)'
expect pass "sign_update with a key file" scripts/test-zz.sh <<< 'printf %s "$seed" | "$tools/sign_update" --ed-key-file - "$f"'
expect pass "a KeychainKeyStore with a fake backend (the compiler requires one)" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'let k = KeychainKeyStore(account: "/p", backend: keychain)'
expect fail "find-generic-password" scripts/test-zz.sh <<< 'security find-generic-password -s x'
expect fail "an import without a keychain" scripts/test-zz.sh <<< 'security import a.p12 -P test -T /usr/bin/codesign'
expect fail "an absolute security path" scripts/test-zz.sh <<< '/usr/bin/security import a.p12 -P test'
expect fail "unlocking the default keychain" scripts/test-zz.sh <<< 'security unlock-keychain -p pw'
expect fail "another keychain variable" scripts/test-zz.sh <<< 'security unlock-keychain -p pw "$keychain_other"'
expect fail "a second call on a search-list line" scripts/test-zz.sh <<< 'x=$(security list-keychains -d user); security import a.p12'
expect fail "setting the search list" scripts/test-zz.sh <<< 'security list-keychains -d user -s "$keychain"'
expect fail "trusting a certificate" scripts/test-zz.sh <<< 'security add-trusted-cert -k "$keychain" x.cer'
expect fail "sign_update without a key file" scripts/test-zz.sh <<< '"$tools/sign_update" "$f"'
expect fail "a second sign_update without a key file" scripts/test-zz.sh <<< '"$tools/sign_update" --ed-key-file - a; "$tools/sign_update" b'
expect fail "generate_appcast without a key file" scripts/test-zz.sh <<< '"$tools/generate_appcast" "$www"'
expect fail "generate_keys" scripts/test-zz.sh <<< '"$tools/generate_keys" -x "$tmp/key"'
expect fail "SecItemCopyMatching in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'SecItemCopyMatching(q as CFDictionary, &out)'
expect fail "SystemKeychain in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'let k = KeychainKeyStore(account: "/p", backend: SystemKeychain())'
expect fail "the frozen app's KeychainStore in a Swift package test" Tests/AitvarasCoreTests/ZZ.swift <<< 'let c = Connector(keychain: KeychainStore())'
expect fail "a KeychainStore with its own service" Tests/AitvarasCoreTests/ZZ.swift <<< 'let k = KeychainStore(service: "test")'
expect fail "a KeychainStore built with .init()" Tests/AitvarasCoreTests/ZZ.swift <<< 'let c = Connector(keychain: .init())'
expect fail "a typed KeychainStore variable" Tests/AitvarasCoreTests/ZZ.swift <<< 'let k: KeychainStore = .init()'
expect pass "checking a KeychainStore's service name" Tests/AitvarasCoreTests/ZZ.swift <<< '#expect(KeychainStore(service: service).service == service)'
expect fail "the login keychain in a Swift package test" Tests/AitvarasCoreTests/ZZ.swift <<< 'let p = "login.keychain-db"'
expect fail "security-framework in a core test" core/crates/aitvaras-ffi/tests/zz.rs <<< 'fn t() { set_generic_password("a", "b", b"c").unwrap(); }'
expect fail "the keyring crate in a server test" core/bins/aitvarasd/tests/zz.rs <<< 'fn t() { keyring::Entry::new("a", "b"); }'
expect fail "the keychain only in a comment" scripts/test-zz.sh <<< 'security unlock-keychain -p pw # see "$keychain"'
expect fail "the keychain named only by another command" scripts/test-zz.sh <<< 'security import a.p12 -P test || rm -f "$keychain"'
expect fail "a quoted security call" scripts/test-zz.sh <<< '"security" import a.p12 -P test'
expect pass "the search-list check as the update test does it" scripts/test-zz.sh <<< '[ "$(security list-keychains -d user)" = "$search_list" ] || fail "the keychain search list changed"'
expect fail "a single-quoted security call" scripts/test-zz.sh <<< "'security' import a.p12 -P test"
expect fail "security through a variable" scripts/test-zz.sh <<< 'security=$(command -v security); "$security" unlock-keychain -p pw'
expect fail "security-framework's search in a core test" core/crates/aitvaras-ffi/tests/zz.rs <<< 'use security_framework::item::ItemSearchOptions;'
expect fail "find_generic_password in a core test" core/crates/aitvaras-ffi/tests/zz.rs <<< 'fn t() { k.find_generic_password("a", "b").unwrap(); }'
expect fail "SecPKCS12Import in a Swift test" Tests/AitvarasCoreTests/ZZ.swift <<< 'SecPKCS12Import(data as CFData, options as CFDictionary, &items)'
expect fail "SecKeychainSetSearchList in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'SecKeychainSetSearchList(list as CFArray)'
expect fail "a fixture using the default keychain" scripts/fixtures/zz.swift <<< 'SecKeychainCopyDefault(&k)'

# An awk that fails on the test-script check must fail the run, not pass it.
wrap="$tmp/awk-fails"
mkdir -p "$wrap"
cat > "$wrap/awk" <<EOF
#!/bin/sh
case "\$*" in *"A call is security by name"*) exit 2 ;; esac
exec $(command -v awk) "\$@"
EOF
chmod +x "$wrap/awk"
if (cd "$tree" && PATH="$wrap:$PATH" scripts/check-rules.sh --base HEAD) > /dev/null 2>&1; then
    echo "  WRONG an awk failure passed the check" >&2
    FAILED=1
else
    echo "  ok    an awk failure fails the check"
fi

exit "$FAILED"
