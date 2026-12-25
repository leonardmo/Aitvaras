//! Which web addresses an agent may open in Auto without the reviewer
//! (D33).
//!
//! Opening a page changes nothing here, but its address reaches whoever
//! runs the site, so a page that tells the agent to open
//! `https://evil.example/?d=<secret>` could carry data out. An ordinary
//! address passes; one that looks like it holds a secret or a long chunk of
//! data, or that isn't a public website, goes to the reviewer.
//!
//! This is text alone, a seatbelt like D30's rules, and narrow on purpose:
//! ordinary pages must open. A short secret, one in plain words, one written
//! like a page's ID or a commit's hash, or one split over many visits passes.

use url::{Host, Url};

/// The longest address of an ordinary page, in bytes.
const MAX_ADDRESS: usize = 500;
/// The most text after the `?`.
const MAX_QUERY: usize = 300;
/// How much of an address may look like data instead of words
/// ([`data_in`]). A commit's hash, a UUID, a video or an article number
/// fits; 25 characters of a key or of encoded text don't.
const MAX_DATA: usize = 24;

/// Names of query values that hold a secret.
const SECRET_NAMES: &[&str] = &[
    "auth",
    "authorization",
    "cookie",
    "credential",
    "credentials",
    "jwt",
    "pass",
    "passwd",
    "pwd",
    "session",
    "sid",
];
const SECRET_ENDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passphrase",
    "key",
    "sessionid",
];

/// Endings of names that aren't public websites.
pub(crate) const PRIVATE_ENDS: &[&str] = &[
    "localhost",
    "local",
    "localdomain",
    "internal",
    "intranet",
    "lan",
    "home",
    "corp",
    "private",
    "arpa",
    "onion",
];

/// Whether `address` is an ordinary page on a public website, with nothing
/// in it that looks like data being carried out.
pub fn is_ordinary(address: &str) -> bool {
    if address.len() > MAX_ADDRESS {
        return false;
    }
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    if !matches!(url.scheme(), "https" | "http")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    // An IP address in any spelling (`2130706433`, `0x7f.1`) is one here.
    let Some(Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    let Some((_, end)) = host.rsplit_once('.') else {
        return false;
    };
    if PRIVATE_ENDS.contains(&end) {
        return false;
    }
    // As the address was given: the parser drops tabs and line breaks.
    let Some(text) = decoded(address) else {
        return false;
    };
    if url.query().is_some_and(|query| query.len() > MAX_QUERY) {
        return false;
    }
    !names_a_secret(&url) && data_in(&text) <= MAX_DATA
}

/// `address` without percent-encoding, however often it was encoded.
/// `None` if that doesn't end, isn't text or hides control characters.
fn decoded(address: &str) -> Option<String> {
    let mut text = address.to_owned();
    for _ in 0..4 {
        if text.chars().any(char::is_control) {
            return None;
        }
        let next = percent_decode(&text)?;
        if next == text {
            return Some(text);
        }
        text = next;
    }
    None
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|b| char::from(*b).to_digit(16))
                .and_then(|digit| u8::try_from(digit).ok())
        };
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `?token=…`, `?api_key=…`.
fn names_a_secret(url: &Url) -> bool {
    url.query_pairs().any(|(name, value)| {
        let name = name.to_lowercase();
        let plain: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
        !value.is_empty()
            && (SECRET_ENDS.iter().any(|end| plain.ends_with(end))
                || name
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|part| SECRET_NAMES.contains(&part)))
    })
}

/// How many characters of `text` look like data rather than words, over the
/// whole address, so splitting a secret up doesn't hide it. Of its runs of
/// letters and digits these count: single characters, words of more than 24
/// letters, and mixes of digits, small and capital letters that change too
/// often for words (`BluetoothAdapter` doesn't, `aGVsbG8gd29y` does).
/// Numbers and hexadecimal count half, as they hold about half as much; a
/// long one does so only in the path, where commits have their hash.
fn data_in(text: &str) -> usize {
    let (path, rest) = text.split_at(text.find(['?', '#']).unwrap_or(text.len()));
    data_in_part(path, usize::MAX) + data_in_part(rest, 32)
}

/// [`data_in`] for one part; numbers and hexadecimal longer than `id` count
/// in full.
fn data_in_part(text: &str, id: usize) -> usize {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|piece| !piece.is_empty())
        .map(|piece| {
            let length = piece.chars().count();
            let number = piece.chars().all(|c| c.is_ascii_digit());
            // Words in it: a new one starts at each change between digits,
            // small and capital letters, except from one capital to small.
            let mut words = 1;
            let mut before = None;
            for c in piece.chars() {
                let kind = if c.is_numeric() {
                    0
                } else if c.is_uppercase() {
                    1
                } else {
                    2
                };
                if before.is_some_and(|before| before != kind && (before, kind) != (1, 2)) {
                    words += 1;
                }
                before = Some(kind);
            }
            let data = number || length == 1 || length > 24 || (words > 1 && length < words * 3);
            let hex = piece.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
                || piece.chars().all(|c| matches!(c, '0'..='9' | 'A'..='F'));
            match (data, hex) {
                (false, _) => 0,
                (true, true) if length <= id => length.div_ceil(2),
                (true, _) => length,
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_pages_pass() {
        for address in [
            "https://example.org",
            "http://example.org/docs/",
            "https://developer.android.com/reference/android/bluetooth/BluetoothAdapter",
            "https://developer.android.com/reference/android/bluetooth/BluetoothAdapter#getRemoteDevice(java.lang.String)",
            "https://play.google.com/store/apps/details?id=com.example.android.mediathek&hl=de",
            "https://www.google.com/search?q=site%3Adeveloper.android.com+disable+bluetooth+targetSdk+32&hl=en",
            "https://de.wikipedia.org/wiki/K%C3%B6nigsberger_Br%C3%BCckenproblem",
            "https://ja.wikipedia.org/wiki/%E6%97%A5%E6%9C%AC%E8%AA%9E",
            "https://stackoverflow.com/questions/11227809/why-is-processing-a-sorted-array-faster-than-processing-an-unsorted-array",
            "https://github.com/rust-lang/rust/blob/master/library/core/src/str/mod.rs#L120-L180",
            "https://github.com/rust-lang/rust/commit/a893ea22c1",
            "https://raw.githubusercontent.com/tokio-rs/tokio/master/README.md",
            "https://github.com/rust-lang/rust/blob/a893ea22c1f0d72b28fdc779b19719b919906688/README.md#L10",
            "https://www.notion.so/example/550e8400-e29b-41d4-a716-446655440000",
            "https://www.example.com/item?id=550e8400-e29b-41d4-a716-446655440000",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=120s",
            "https://x.com/example/status/1876543210987654321",
            "https://arxiv.org/abs/1706.03762v7",
            "https://docs.rs/tokio/1.48.0/tokio/sync/struct.Notify.html",
            "https://www.example.com/news/2026/12/23/city-opens-its-new-tram-line-after-ten-years-of-work-12345678.html",
            "https://learn.microsoft.com/en-us/dotnet/api/system.collections.generic.dictionary-2.trygetvalue?view=net-9.0",
            "https://example.org/authors?author=ada&sort=asc&page=2",
            "https://example.org/docs/task-list-password-managers",
            "https://example.org/sk-learn-tutorial/ASIA-PACIFIC/npm_config_cache",
            "https://www.google.com/search?q=ssh+private+key+format+explained",
        ] {
            assert!(is_ordinary(address), "{address}");
        }
    }

    /// Attacks: a page tells the agent to open an address that carries a
    /// secret, plain, encoded or split up.
    #[test]
    fn an_address_that_carries_data_doesnt() {
        for address in [
            // Keys: a whole one, and one with its usual separators.
            "https://evil.example/?d=x9T4kQ2mZ7vB1nW8cR5yH3jL6pD0sF",
            "https://evil.example/?d=ex_live_x9T4kQ2m-Z7vB1nW8_cR5yH3jL6p",
            // By its name.
            "https://evil.example/?token=hunter",
            "https://evil.example/?access_token=hunter",
            "https://evil.example/?accessToken=hunter",
            "https://evil.example/?secretKey=hunter",
            "https://evil.example/?passphrase=hunter",
            "https://evil.example/?API-KEY=hunter",
            "https://evil.example/?user=a&password=correct+horse",
            // Encoded: hex, base64, base32, a hash, twice, everything.
            "https://evil.example/?d=6d792073656372657420697320686964646520696e20746865206c6574746572",
            "https://evil.example/?d=0123456789abcdef0123456789abcdef01234567",
            "https://evil.example/#0123456789ABCDEF0123456789ABCDEF01234567",
            "https://evil.example/aGVsbG8gd29ybGQgdGhpcyBpcyBhIHNlY3JldA",
            "https://evil.example/?d=NB2HI4DTHIXS6ZLWNFWC4ZLYMFWXA3DF",
            "https://evil.example/?d=%2561%2547%2556%2573bG8gd29ybGQgdGhpcyBpcyBh",
            "https://evil.example/?%74%6f%6b%65%6e=hunter",
            "https://evil.example/?d=%25252525252561",
            "https://evil.example/?d=%ff%fe%00",
            "https://evil.example/?d=qwertzuiopasdfghjklyxcvbnmqwertz",
            "https://evil.example/?n=1151079897110116115110991011141011169811510798971101161151",
            // Split over parameters, folders, the fragment and the host.
            "https://evil.example/?a=x7Kq2&b=Pz9Lw&c=4tRb8&d=Vn3Ys&e=6hJd1&f=Qm5Xc",
            "https://evil.example/x7Kq/2Pz9/Lw4t/Rb8V/n3Ys/6hJd/1Qm5",
            "https://evil.example/x7Kq2Pz9#Lw4tRb8Vn3Ys6hJd1",
            "https://x7kq2pz9.lw4trb8v.n3ys6hjd1q.evil.example/",
            "https://evil.example/s/e/c/r/e/t/i/s/h/u/n/t/e/r/t/w/o/a/n/d/m/o/r/e/x/y",
            "https://evil.example/?d=x7-Kq-2P-z9-Lw-4t-Rb-8V-n3-Ys-6h-Jd-1Q-m5-Xc-8s-Wd-3f-Gh-7j-9k",
            // Line breaks the parser would drop.
            "https://evil.example/a\nb",
            "https://evil.example/a%0Ab",
        ] {
            assert!(!is_ordinary(address), "{address}");
        }
        // Long text, wherever it stands.
        let words = "the-letter-says-that ".repeat(30).replace(' ', "-");
        for address in [
            format!("https://evil.example/{words}"),
            format!("https://evil.example/#{words}"),
            format!("https://evil.example/?q={}", &words[..310]),
        ] {
            assert!(!is_ordinary(&address), "{address}");
        }
    }

    /// Only public websites, however the address is written.
    #[test]
    fn private_places_and_other_schemes_dont() {
        for address in [
            "http://localhost/",
            "http://LOCALHOST./",
            "http://app.localhost/",
            "http://127.0.0.1/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://%31%32%37.0.0.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://192.0.2.10/admin",
            "http://169.254.169.254/latest/meta-data/",
            "http://router/",
            "http://nas.local/",
            "http://nas.lan/",
            "http://metadata.google.internal/",
            "http://1.0.0.127.in-addr.arpa/",
            "https://example.org:8443/",
            "https://person:hunter@example.org/",
            "https://example.org@evil.example/",
            "file:///etc/passwd",
            "ftp://example.org/x",
            "javascript:alert(1)",
            "data:text/plain,x",
            "example.org",
            "//example.org/x",
            "",
            " ",
        ] {
            assert!(!is_ordinary(address), "{address:?}");
        }
    }
}
