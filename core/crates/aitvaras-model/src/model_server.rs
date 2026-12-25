//! Addresses of the model servers the user runs (Ollama, LM Studio,
//! llama.cpp, others with an OpenAI-compatible address), in the one form
//! that is stored, shown and connected to (local-models.md, "Model access").

use std::net::IpAddr;

use url::{Host, Url};

use crate::mcp::is_private;

/// The longest address, in bytes.
const MAX_ADDRESS: usize = 500;

/// A model server's address: a scheme, a host and a port. It never holds a
/// key or a login, so it can be stored, logged and shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ServerAddress(Url);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidAddress {
    #[error("Enter an address like http://127.0.0.1:11434, without a login, a path or a key.")]
    Malformed,
    #[error("A server on the internet needs https://.")]
    Unencrypted,
}

impl ServerAddress {
    /// Reads what the user or an agent entered. Without a scheme it is
    /// plain HTTP, as local servers are.
    pub fn parse(text: &str) -> Result<Self, InvalidAddress> {
        let text = text.trim();
        let hidden = |c: char| c.is_control() || c.is_whitespace();
        if text.is_empty() || text.len() > MAX_ADDRESS || text.contains(hidden) {
            return Err(InvalidAddress::Malformed);
        }
        let text = if text.contains("://") {
            text.to_owned()
        } else {
            format!("http://{text}")
        };
        let mut url = Url::parse(&text).map_err(|_| InvalidAddress::Malformed)?;
        let plain = matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.host_str().is_some_and(|host| !host.is_empty())
            && url.port_or_known_default().is_some_and(|port| port != 0);
        if !plain {
            return Err(InvalidAddress::Malformed);
        }
        // `/v1` is where every such server has its models. Another path can
        // hold a gateway's key.
        if !matches!(url.path().trim_end_matches('/'), "" | "/v1") {
            return Err(InvalidAddress::Malformed);
        }
        url.set_path("");
        let address = ServerAddress(url);
        // A name grows when it is written in ASCII, and this form is read
        // again.
        if address.to_string().len() > MAX_ADDRESS {
            return Err(InvalidAddress::Malformed);
        }
        if let Some(ip) = address.ip() {
            if ip.is_unspecified() || ip.is_multicast() {
                return Err(InvalidAddress::Malformed);
            }
            if !address.encrypted() && !is_private(ip) {
                return Err(InvalidAddress::Unencrypted);
            }
        }
        Ok(address)
    }

    pub fn encrypted(&self) -> bool {
        self.0.scheme() == "https"
    }

    /// The host's address, if it isn't a name.
    pub fn ip(&self) -> Option<IpAddr> {
        match self.0.host()? {
            Host::Ipv4(ip) => Some(ip.into()),
            Host::Ipv6(ip) => Some(IpAddr::from(ip).to_canonical()),
            Host::Domain(_) => None,
        }
    }

    /// The host as in the URL: `[::1]` with its brackets.
    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    pub fn port(&self) -> u16 {
        self.0.port_or_known_default().unwrap_or_default()
    }

    /// The address of `path` (`/v1/models`) there.
    pub fn at(&self, path: &str) -> String {
        format!("{self}{path}")
    }
}

impl std::fmt::Display for ServerAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_str().trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_one_form() {
        for (entered, stored) in [
            ("http://localhost:11434", "http://localhost:11434"),
            ("localhost:11434", "http://localhost:11434"),
            (" 127.0.0.1:1234/v1/ ", "http://127.0.0.1:1234"),
            ("http://127.1:8080", "http://127.0.0.1:8080"),
            ("http://[::1]:8080/", "http://[::1]:8080"),
            ("HTTP://Box.Example:8000/v1", "http://box.example:8000"),
            ("http://192.168.1.20", "http://192.168.1.20"),
        ] {
            let address = ServerAddress::parse(entered).unwrap();
            assert_eq!(address.to_string(), stored, "{entered}");
            assert_eq!(ServerAddress::parse(stored), Ok(address), "{entered}");
        }
        let address = ServerAddress::parse("http://[::1]:8080").unwrap();
        assert_eq!(address.at("/v1/models"), "http://[::1]:8080/v1/models");
        assert_eq!((address.host(), address.port()), ("[::1]", 8080));
    }

    #[test]
    fn a_login_a_query_or_plain_http_to_the_internet_is_refused() {
        use InvalidAddress::{Malformed, Unencrypted};
        for (entered, error) in [
            ("", Malformed),
            ("http://", Malformed),
            ("http://user:pw@127.0.0.1", Malformed),
            ("http://127.0.0.1?key=x", Malformed),
            ("http://127.0.0.1#x", Malformed),
            ("http://0.0.0.0:11434", Malformed),
            ("http://127.0.0.1:0", Malformed),
            ("file:///etc/hosts", Malformed),
            ("unix:///tmp/x", Malformed),
            ("http://127.0.0.1/a b", Malformed),
            // A gateway's key can be part of its path.
            ("https://box.example/s3cr3t/v1", Malformed),
            ("https://box.example/v1/s3cr3t", Malformed),
            ("https://box.example/api", Malformed),
            ("http://127.0.0.1/\u{202e}x y", Malformed),
            ("http://8.8.8.8:11434", Unencrypted),
            ("http://[::ffff:8.8.8.8]", Unencrypted),
        ] {
            assert_eq!(ServerAddress::parse(entered), Err(error), "{entered}");
        }
        assert!(ServerAddress::parse("https://8.8.8.8").is_ok());
        // It grows when it is written in ASCII; what is kept has to be read
        // again.
        let long = format!("http://{}example", "\u{e9}.".repeat(150));
        assert!(long.len() < MAX_ADDRESS);
        assert_eq!(ServerAddress::parse(&long), Err(Malformed));
    }
}
