//! A repository's address as data (projects.md, "The code on each device").
//!
//! It comes from a clone's settings, another device or the synced project
//! and ends up in a git command, so [`RepoAddress`] is the only way there:
//! four transports that only fetch, no options, and no user name with a
//! password in it, nor a query, which may hold a token.

use std::fmt;

/// Longer ones are nobody's.
const MAX_BYTES: usize = 2048;

/// An address git may fetch from, safe to store, sync, show and log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoAddress {
    text: String,
    scheme: Scheme,
    host: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Https,
    Http,
    Ssh,
    Git,
}

/// A user name or host as it may stand in an ssh command.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(['-', '.'])
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

impl RepoAddress {
    /// `None` for anything else than an `https`, `http`, `ssh` or `git`
    /// address or `user@host:path`: a path on this device, a transport that
    /// runs a program (`ext::`), an option.
    pub fn parse(address: &str) -> Option<Self> {
        let address = address.trim();
        if address.is_empty()
            || address.len() > MAX_BYTES
            || address.starts_with('-')
            || address
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return None;
        }
        match url::Url::parse(address) {
            Ok(url) => Self::from_url(url),
            Err(_) => Self::from_scp(address),
        }
    }

    fn from_url(mut url: url::Url) -> Option<Self> {
        let scheme = match url.scheme() {
            "https" => Scheme::Https,
            "http" => Scheme::Http,
            "ssh" => Scheme::Ssh,
            "git" => Scheme::Git,
            _ => return None,
        };
        let host = url.host_str()?.to_owned();
        let bracketed = host.starts_with('[') && host.ends_with(']');
        if !(bracketed || plain(&host)) || url.path().len() < 2 || url.path().starts_with("/-") {
            return None;
        }
        url.set_password(None).ok()?;
        // Over ssh the user is part of the address (`git@…`).
        if scheme != Scheme::Ssh || !plain(url.username()) {
            url.set_username("").ok()?;
        }
        url.set_query(None);
        url.set_fragment(None);
        Some(RepoAddress {
            text: url.to_string(),
            scheme,
            host,
        })
    }

    /// `user@host:path`.
    fn from_scp(address: &str) -> Option<Self> {
        let (at, path) = address.split_once(':')?;
        let (user, host) = at.split_once('@')?;
        if !plain(user)
            || !plain(host)
            || path.is_empty()
            || path.starts_with(['-', ':'])
            || !path.bytes().all(|b| b.is_ascii_graphic())
        {
            return None;
        }
        Some(RepoAddress {
            text: address.to_owned(),
            scheme: Scheme::Ssh,
            host: host.to_owned(),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// It signs in with a key, not with a name and password.
    pub fn is_ssh(&self) -> bool {
        self.scheme == Scheme::Ssh
    }

    /// The transports git may use for it, also after the user's own
    /// `insteadOf` settings: never one that is less safe than its own.
    pub(super) fn transports(&self) -> &'static str {
        match self.scheme {
            Scheme::Https | Scheme::Ssh => "https:ssh",
            Scheme::Http => "https:ssh:http",
            Scheme::Git => "https:ssh:git",
        }
    }
}

impl fmt::Display for RepoAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(address: &str) -> Option<String> {
        RepoAddress::parse(address).map(|a| a.to_string())
    }

    #[test]
    fn a_password_never_stays_in_an_address() {
        for (given, kept) in [
            (
                "https://alex:s3cret@git.example.com/team/site.git",
                "https://git.example.com/team/site.git",
            ),
            (
                "https://s3cret@git.example.com/team/site.git",
                "https://git.example.com/team/site.git",
            ),
            (
                "https://git.example.com/site.git?access_token=s3cret#s3cret",
                "https://git.example.com/site.git",
            ),
            (
                "ssh://git:s3cret@git.example.com:2222/site.git",
                "ssh://git@git.example.com:2222/site.git",
            ),
            (
                "ssh://s3cret%20x@git.example.com/site.git",
                "ssh://git.example.com/site.git",
            ),
            (
                "git@git.example.com:team/site.git",
                "git@git.example.com:team/site.git",
            ),
            (
                " https://git.example.com/site ",
                "https://git.example.com/site",
            ),
            (
                "https://[2001:db8::1]/site.git",
                "https://[2001:db8::1]/site.git",
            ),
        ] {
            assert_eq!(clean(given).as_deref(), Some(kept), "{given}");
            assert_eq!(clean(kept).as_deref(), Some(kept), "stays as it is");
        }
        // The password would be read as part of the path.
        assert_eq!(clean("alex:s3cret@git.example.com:site.git"), None);
    }

    #[test]
    fn an_address_that_could_run_something_is_none() {
        for hostile in [
            "ext::sh -c touch% pwned",
            "ext::sh",
            "ext::https://git.example.com/x",
            "fd::7",
            "file:///home/user/site",
            "/home/user/site",
            "../site",
            "C:\\site",
            "-u./payload",
            "--upload-pack=touch pwned",
            "-oProxyCommand=touch@git.example.com:x",
            "ssh://-oProxyCommand=touch/x",
            "ssh://git@-oProxyCommand=touch/x",
            "git@-oProxyCommand=touch:x",
            "-git@git.example.com:x",
            "git@git.example.com:-x",
            "git@git.example.com::x",
            "ssh://git.example.com/-x",
            "https://git.example.com",
            "https:///x",
            "https://git.example.com/a\nb",
            "git@git.example.com:a b",
            "git@$(touch pwned):x",
            "javascript:alert(1)",
            "ftp://git.example.com/x",
            "",
        ] {
            assert_eq!(clean(hostile), None, "{hostile:?}");
        }
        let long = format!("https://git.example.com/{}", "x".repeat(MAX_BYTES));
        assert_eq!(clean(&long), None);
    }
}
