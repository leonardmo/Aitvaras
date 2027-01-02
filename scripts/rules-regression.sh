#!/usr/bin/env bash
# Regression tests for scripts/check-rules.sh: each planted breach (a test that
# could reach the user's Keychain, a provider's API address, mail sending, an
# edited migration) must fail the check, and the safe shapes this repository
# uses must pass. Every case runs in a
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
cp scripts/check-rules.sh scripts/check-crash-patterns.py scripts/word-lists.txt "$tree/scripts/"
# It reads all the code, so it runs only in its own section.
without_lists() { printf '#!/bin/sh\nexit 0\n' > "$tree/scripts/check-word-lists.py"; }
without_lists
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
expect fail "the login keychain in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'let p = "login.keychain-db"'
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
expect fail "SecPKCS12Import in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'SecPKCS12Import(data as CFData, options as CFDictionary, &items)'
expect fail "SecKeychainSetSearchList in a Mac test" apps/macos/AitvarasMac/Tests/AitvarasMacUITests/ZZ.swift <<< 'SecKeychainSetSearchList(list as CFArray)'
expect fail "a fixture using the default keychain" scripts/fixtures/zz.swift <<< 'SecKeychainCopyDefault(&k)'

echo "Provider addresses and mail"
expect fail "a provider's API address in the core" core/crates/aitvaras-chat/src/zz.rs <<< 'const URL: &str = "https://api.anthropic.com/v1/messages";'
expect fail "a provider's API address in the Mac app" apps/macos/AitvarasMac/Sources/AitvarasMacUI/ZZ.swift <<< 'let url = "https://api.openai.com/v1"'
expect fail "a provider's API address in the Android app" apps/android/app/src/main/kotlin/ZZ.kt <<< 'val url = "https://openrouter.ai/api"'
expect fail "a provider's API address in a script" scripts/zz.sh <<< 'curl https://api.anthropic.com/v1/messages'
expect fail "a provider's API address in the server's install files" deploy/zz.sh <<< 'curl https://api.openai.com/v1'
expect fail "an SMTP address in a script" scripts/zz.sh <<< 'curl smtp://mail.example.org'
expect fail "an SMTP address in the server's install files" deploy/zz.sh <<< 'curl smtp://mail.example.org'
expect pass "a provider's name without an address" core/crates/aitvaras-chat/src/zz.rs <<< '// Anthropic and OpenAI'
expect fail "an SMTP client in the core" core/crates/aitvaras-chat/src/zz.rs <<< 'use lettre::Message;'
expect fail "a mail composer in the Mac app" apps/macos/AitvarasMac/Sources/AitvarasMacUI/ZZ.swift <<< 'let s = NSSharingService(named: .composeEmail)'
expect fail "an SMTP address in the Android app" apps/android/app/src/main/kotlin/ZZ.kt <<< 'val s = "smtp://mail.example.org"'

echo "Hard-coded lists"
cp scripts/check-word-lists.py "$tree/scripts/"
expect fail "a list of services in the core" core/crates/aitvaras-chat/src/zz.rs <<< 'const S: &[&str] = &["a", "b", "c", "d", "e", "f", "g", "h"];'
expect fail "a long match over names" core/crates/aitvaras-chat/src/zz.rs <<< 'fn f(s: &str) -> bool { matches!(s, "a" | "b" | "c" | "d" | "e" | "f" | "g" | "h") }'
expect fail "a list with comments in between" apps/android/app/src/main/kotlin/ZZ.kt <<< $'val s = setOf("a", "b", "c", "d", // more\n "e", "f", "g", "h")'
expect fail "one more rule about a command" core/crates/aitvaras-commands/src/zz.rs <<< 'fn f(s: &str) -> bool { s == "tool" }'
# The list file against its base, in a small repository of its own.
lists="$tmp/lists"
git init -q "$lists"
mkdir -p "$lists/scripts" "$lists/core/crates/aitvaras-commands/src"
cp scripts/check-word-lists.py "$lists/scripts/"
commands=core/crates/aitvaras-commands/src
# lists_are <pass|fail> <description> [<number of rules> <file> <kind>]...
lists_are() {
    local want=$1 what=$2 got
    shift 2
    rm -f "$lists/$commands"/*
    : > "$lists/scripts/word-lists.txt"
    while [[ $# -gt 0 ]]; do
        printf '"rule"; %.0s' $(seq "$1") > "$lists/$commands/$2"
        echo "$1 $commands/$2 $3" >> "$lists/scripts/word-lists.txt"
        shift 3
    done
    if (cd "$lists" && scripts/check-word-lists.py --base HEAD) > /dev/null 2>&1; then got=pass; else got=fail; fi
    if [[ "$got" == "$want" ]]; then
        echo "  ok    $what"
    else
        echo "  WRONG $what (expected $want, got $got)" >&2
        FAILED=1
    fi
}
lists_are pass "the first version of the list file" 4 a.rs "command: x" 4 b.rs "old: x" 4 c.rs "fixed: x" 4 d.rs "guard: x"
git -C "$lists" add -A
git -C "$lists" -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false commit -q -m base
lists_are fail "a bigger command entry" 5 a.rs "command: x" 4 b.rs "old: x"
lists_are fail "a bigger old entry" 4 a.rs "command: x" 5 b.rs "old: x"
lists_are fail "a bigger command entry renamed to fixed" 5 a.rs "fixed: x" 4 b.rs "old: x"
lists_are fail "a new command entry" 4 a.rs "command: x" 4 b.rs "old: x" 1 e.rs "command: x"
lists_are fail "a new command entry in the room of a shorter old one" 4 a.rs "command: x" 1 b.rs "old: x" 3 e.rs "command: x"
lists_are fail "an unknown kind" 4 a.rs "fine: x"
lists_are fail "a file listed twice" 4 a.rs "command: x" 4 a.rs "command: x"
lists_are pass "a command file split in two" 1 a.rs "command: x" 3 e.rs "command: x" 4 b.rs "old: x"
lists_are pass "a bigger fixed and a bigger guard entry" 4 a.rs "command: x" 4 b.rs "old: x" 5 c.rs "fixed: x" 5 d.rs "guard: x"
lists_are pass "smaller entries" 1 a.rs "command: x" 1 b.rs "old: x"
# An old list got shorter: its number must follow, and --lower writes it.
for kind in command old; do
    rm "$lists/$commands"/*; printf '"rule";' > "$lists/$commands/a.rs"
    echo "4 $commands/a.rs $kind: x" > "$lists/scripts/word-lists.txt"
    if (cd "$lists" && scripts/check-word-lists.py --base HEAD) > /dev/null 2>&1 \
        || ! (cd "$lists" && scripts/check-word-lists.py --lower --base HEAD) > /dev/null 2>&1; then
        echo "  WRONG room left in an entry of kind $kind" >&2
        FAILED=1
    else
        echo "  ok    room left in an entry of kind $kind"
    fi
done
# For the others that is no failure. --lower writes the number.
rm "$lists/$commands"/*; printf '"rule";' > "$lists/$commands/c.rs"
echo "9 $commands/c.rs fixed: x" > "$lists/scripts/word-lists.txt"
if (cd "$lists" && scripts/check-word-lists.py --base HEAD && scripts/check-word-lists.py --lower --base HEAD) > /dev/null 2>&1 \
    && [[ $(cat "$lists/scripts/word-lists.txt") == "1 $commands/c.rs fixed: x" ]]; then
    echo "  ok    a list that got shorter"
else
    echo "  WRONG a list that got shorter" >&2
    FAILED=1
fi
expect pass "a short list" core/crates/aitvaras-chat/src/zz.rs <<< 'const S: &[&str] = &["a", "b", "c"];'
expect pass "a list in a comment" core/crates/aitvaras-chat/src/zz.rs <<< '// "a", "b", "c", "d", "e", "f", "g", "h"'
expect pass "a list in a test module" core/crates/aitvaras-chat/src/zz.rs <<< $'#[cfg(test)]\nmod tests {\n    const S: &[&str] = &["a", "b", "c", "d", "e", "f", "g", "h"];\n}'
expect pass "a list in an integration test" core/crates/aitvaras-chat/tests/zz.rs <<< 'const S: &[&str] = &["a", "b", "c", "d", "e", "f", "g", "h"];'
without_lists

echo "Crash patterns"
# crash_expect: as expect, with only that script and the planted file, which is
# much faster. The two crashes that happened go through the whole check.
mac=apps/macos/AitvarasMac/Sources/AitvarasMacUI/ZZ.swift
android=apps/android/app/src/main/kotlin/ZZ.kt
crash="$tmp/crash"
mkdir -p "$crash/$(dirname "$mac")" "$crash/$(dirname "$android")"
crash_expect() {
    local want=$1 what=$2 file=$3 got
    : > "$crash/$mac"
    : > "$crash/$android"
    cat > "$crash/$file"
    if scripts/check-crash-patterns.py "$crash" > /dev/null 2>&1; then got=pass; else got=fail; fi
    if [[ "$got" == "$want" ]]; then
        echo "  ok    $what"
    else
        echo "  WRONG $what (expected $want, got $got)" >&2
        FAILED=1
    fi
}
expect fail "the crash of a shrinking turn box: rows by position" $mac <<< 'ForEach(model.summary.facts.indices, id: \.self) { FactLine(fact: model.summary.facts[$0]) }'
crash_expect fail "rows by position over two lines" $mac <<< $'ForEach(\n    rows.indices, id: \\.self\n) { index in Row(rows[index]) }'
crash_expect fail "rows by a range of the count" $mac <<< 'ForEach(0..<rows.count, id: \.self) { Row(rows[$0]) }'
crash_expect fail "a look-up by the number beside the item" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { Row(rows[$0.offset]) }'
crash_expect fail "a look-up of the row before" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { index, row in Row(row, after: rows[index - 1]) }'
crash_expect fail "a look-up in a string" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { index, row in Text("after \(rows[index - 1].name(or: "none"))") }'
crash_expect fail "a look-up in a range" $mac <<< 'ForEach(0..<shown, id: \.self) { Row(rows[$0]) }'
crash_expect fail "a look-up by the first of a zip" $mac <<< 'ForEach(Array(zip(rows.indices, rows)), id: \.0) { Row(rows[$0.0 - 1]) }'
crash_expect fail "a look-up by the second of a zip" $mac <<< 'ForEach(Array(zip(rows, rows.indices)), id: \.1) { row, index in Row(row, after: rows[index - 1]) }'
crash_expect fail "a look-up by the number of a numbered zip" $mac <<< 'ForEach(Array(zip(rows, details).enumerated()), id: \.offset) { index, pair in Row(pair.0, after: rows[index - 1]) }'
crash_expect fail "rows by position below a text with \${" $mac <<< $'let shell = """\n${HOME\n"""\nForEach(rows.indices, id: \\.self) { Row(rows[$0]) }'
crash_expect pass "rows by item" $mac <<< 'ForEach(rows) { Row($0) }'
crash_expect pass "a look-up by the item" $mac <<< 'ForEach(devices, id: \.self) { device in Row(names[device]) }'
crash_expect pass "an item beside its number" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { Row($0.element, first: $0.offset == 0) }'
crash_expect pass "a number of bars" $mac <<< 'ForEach(1...bars, id: \.self) { bar in Bar(filled: bar <= level) }'
crash_expect pass "rows by position in a comment" $mac <<< '// ForEach(rows.indices, id: \.self) { Row(rows[$0]) }'
crash_expect pass "an item zipped with its number" $mac <<< 'ForEach(Array(zip(rows.indices, rows)), id: \.0) { index, row in Row(row, first: index == 0) }'
crash_expect pass "the first items" $mac <<< 'ForEach(rows[..<min(3, rows.count)]) { Row($0) }'
crash_expect pass "a color in turn" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { index, row in Row(row, colors[index % colors.count]) }'
crash_expect pass "a look-up that checks" $mac <<< 'ForEach(Array(rows.enumerated()), id: \.offset) { index, row in Row(row, after: rows[safe: index - 1]) }'
crash_expect pass "rows by position in a text" $mac <<< 'let hint = "ForEach(rows.indices, id: \.self) { rows[$0] }"'
crash_expect fail "rows by position on Android" $android <<< 'items(rows.size) { Row(rows[it]) }'
crash_expect fail "a look-up of the row before on Android" $android <<< 'itemsIndexed(rows) { index, row -> Row(row, rows[index - 1]) }'
crash_expect fail "a look-up in a string on Android" $android <<< 'itemsIndexed(rows) { index, row -> Text("after ${rows[index - 1].name}") }'
crash_expect fail "a look-up by a fixed count on Android" $android <<< 'items(3) { Row(rows[it]) }'
crash_expect fail "rows by a capped count on Android" $android <<< 'items(shown.coerceAtMost(rows.size)) { Row(rows[it]) }'
crash_expect fail "rows by position below a raw regex on Android" $android <<< $'val P = Regex("""\\((\\d+)""")\nfun a() { items(rows.size) { Row(rows[it]) } }'
crash_expect fail "rows by position below a raw text that ends in a backslash" $android <<< $'val P = """a\\"""\nfun a() { items(rows.size) { Row(rows[it]) } }'
crash_expect pass "the first items on Android" $android <<< 'items(rows.take(rows.size - 1)) { Row(it) }'
crash_expect pass "a look-up by the item of a cut list on Android" $android <<< 'items(rows.take(rows.size - hidden), key = { it.id }) { row -> Row(row, states[row.id]) }'
crash_expect pass "rows by item on Android" $android <<< 'itemsIndexed(rows, key = { _, it -> it.id }) { index, row -> Row(row, last = index == rows.lastIndex) }'
day='NotificationCenter.default.addObserver(self, selector: #selector(dayChanged), name: .NSCalendarDayChanged, object: nil)'
expect fail "the crash at midnight: a method bound to the main thread" $mac <<< "$day"$'\n@objc private func dayChanged(_ note: Notification) { update() }'
crash_expect fail "the same, still assuming the main thread" $mac <<< "$day"$'\n@objc private nonisolated func dayChanged(_ note: Notification) { MainActor.assumeIsolated { update() } }'
crash_expect fail "the same below a line that is nonisolated" $mac <<< "$day"$'\nnonisolated static let height = 28.0\n@objc private func dayChanged(_ note: Notification) { update() }'
crash_expect fail "a method that only says it is unsafe" $mac <<< "$day"$'\n@objc private nonisolated(unsafe) func dayChanged(_ note: Notification) { update() }'
crash_expect pass "nonisolated on the line above the method" $mac <<< "$day"$'\n@objc\nprivate nonisolated\nfunc dayChanged(_ note: Notification) { queue.async { self.update() } }'
crash_expect fail "a method the check can't find" $mac <<< "$day"
crash_expect pass "a method on any thread that switches" $mac <<< "$day"$'\n@objc private nonisolated func dayChanged(_ note: Notification) { DispatchQueue.main.async { self.update() } }'
crash_expect fail "a plain block on the sender's thread" $mac <<< 'center.addObserver(forName: name, object: nil, queue: nil) { _ in queue.async { again() } }'
crash_expect fail "a block on the sender's thread" $mac <<< 'center.addObserver(forName: name, object: nil, queue: nil) { _ in MainActor.assumeIsolated { update() } }'
crash_expect fail "a Sendable block that assumes the main thread" $mac <<< 'center.addObserver(forName: name, object: nil, queue: nil) { @Sendable _ in MainActor.assumeIsolated { update() } }'
crash_expect pass "a block on the main queue" $mac <<< 'center.addObserver(forName: name, object: nil, queue: .main) { _ in MainActor.assumeIsolated { update() } }'
crash_expect pass "a Sendable block" $mac <<< 'center.addObserver(forName: name, object: nil, queue: nil) { @Sendable _ in queue.async { again() } }'
crash_expect fail "a publisher on the sender's thread" $mac <<< 'view.onReceive(NotificationCenter.default.publisher(for: name)) { _ in update() }'
crash_expect pass "a publisher that switches first" $mac <<< 'view.onReceive(NotificationCenter.default.publisher(for: name).receive(on: DispatchQueue.main)) { _ in update() }'

echo "Migrations"
# expect_change <description> <command run in the tree>: must fail the check.
expect_change() {
    (cd "$tree" && eval "$2")
    if (cd "$tree" && scripts/check-rules.sh --base HEAD) > /dev/null 2>&1; then
        echo "  WRONG $1 (expected fail, got pass)" >&2
        FAILED=1
    else
        echo "  ok    $1"
    fi
    git -C "$tree" checkout -q HEAD -- core/crates/aitvaras-store
}
first=$(git ls-files 'core/crates/aitvaras-store/migrations/*' | head -n 1)
expect_change "an edited migration" "echo '-- edited' >> '$first'"
expect_change "a deleted migration" "rm '$first'"
expect_change "a migration taken off the list" \
    "sed -i.bak '/MIGRATIONS: &\\[/,/^\\];/{/\"0001_/d;}' core/crates/aitvaras-store/src/migrate.rs && rm core/crates/aitvaras-store/src/migrate.rs.bak"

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
