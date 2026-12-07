//! Test release feed: a test signing key, release archives (including
//! hostile ones) and a loopback HTTP server that serves them.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use aitvarasd::update::{
    ARCHIVE_BINARY, ARCHIVE_HELPER, Asset, MANIFEST_NAME, Manifest, SIGNATURE_NAME,
    SIGNING_CONTEXT, UpdateKey,
};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

pub const RUNNING: &str = aitvarasd::VERSION;
pub const NEWER: &str = "99.0.0";
pub const OLDER: &str = "0.0.1";

pub struct TestKey(Ed25519KeyPair);

impl TestKey {
    pub fn generate() -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("key");
        TestKey(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("key"))
    }

    pub fn public(&self) -> UpdateKey {
        let bytes: [u8; 32] = self.0.public_key().as_ref().try_into().expect("32 bytes");
        UpdateKey::from_bytes(bytes)
    }

    pub fn public_base64(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }

    /// The release workflow's signature: over the context and the bytes.
    pub fn sign(&self, manifest: &[u8]) -> Vec<u8> {
        let mut message = SIGNING_CONTEXT.to_vec();
        message.extend_from_slice(manifest);
        STANDARD.encode(self.0.sign(&message).as_ref()).into_bytes()
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn target() -> String {
    aitvarasd::update::current_target()
}

/// A stand-in binary that answers `version` like the real one.
pub fn fake_binary(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\nif [ \"$1\" = version ]; then echo {version}; exit 0; fi\nexit 3\n")
        .into_bytes()
}

/// A stand-in sandbox helper that answers `--version` like the real one.
pub fn fake_helper(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit 0; fi\nexit 126\n")
        .into_bytes()
}

pub enum Entry {
    File(&'static str, Vec<u8>),
    /// A name written raw into the header, bypassing the tar crate's own
    /// path checks, as an attacker would.
    RawName(&'static str, Vec<u8>),
    Symlink(&'static str, &'static str),
}

pub fn archive(entries: Vec<Entry>) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(gz);
    for entry in entries {
        match entry {
            Entry::File(path, data) => {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_entry_type(tar::EntryType::Regular);
                builder
                    .append_data(&mut header, path, data.as_slice())
                    .expect("append");
            }
            Entry::RawName(path, data) => {
                let mut header = tar::Header::new_old();
                header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_entry_type(tar::EntryType::Regular);
                header.set_cksum();
                builder.append(&header, data.as_slice()).expect("append");
            }
            Entry::Symlink(path, to) => {
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_entry_type(tar::EntryType::Symlink);
                builder.append_link(&mut header, path, to).expect("link");
            }
        }
    }
    builder.into_inner().expect("tar").finish().expect("gz")
}

pub fn good_archive(version: &str) -> Vec<u8> {
    archive(vec![
        Entry::File("README", b"aitvarasd".to_vec()),
        Entry::File(ARCHIVE_BINARY, fake_binary(version)),
        Entry::File(ARCHIVE_HELPER, fake_helper(version)),
    ])
}

pub fn file_name(version: &str) -> String {
    format!("aitvarasd-{version}-{}.tar.gz", target())
}

pub fn manifest(version: &str, archive: &[u8]) -> Vec<u8> {
    serde_json::to_vec(&Manifest {
        product: "aitvarasd".into(),
        version: version.into(),
        assets: vec![Asset {
            target: target(),
            file: file_name(version),
            sha256: sha256_hex(archive),
        }],
    })
    .expect("json")
}

#[derive(Clone)]
struct Route {
    body: Vec<u8>,
    /// Send only the first half, then hang up (an interrupted download).
    cut: bool,
}

/// Serves files on 127.0.0.1 until dropped. Paths are relative to the feed
/// base, like GitHub's: `latest/download/<file>`, `download/v<ver>/<file>`.
#[derive(Clone)]
pub struct FeedServer {
    pub base: String,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    hits: Arc<Mutex<Vec<String>>>,
}

impl FeedServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}/releases", listener.local_addr().expect("addr"));
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let hits: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r, h) = (routes.clone(), hits.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let path = path.strip_prefix("/releases/").unwrap_or("").to_owned();
                h.lock().expect("hits").push(path.clone());
                let route = r.lock().expect("routes").get(&path).cloned();
                let _ = match route {
                    Some(route) => {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            route.body.len()
                        );
                        let body = if route.cut {
                            &route.body[..route.body.len() / 2]
                        } else {
                            &route.body[..]
                        };
                        stream
                            .write_all(head.as_bytes())
                            .and_then(|()| stream.write_all(body))
                    }
                    None => stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    ),
                };
            }
        });
        FeedServer { base, routes, hits }
    }

    pub fn put(&self, path: &str, body: Vec<u8>) {
        self.routes
            .lock()
            .expect("routes")
            .insert(path.into(), Route { body, cut: false });
    }

    pub fn put_cut(&self, path: &str, body: Vec<u8>) {
        self.routes
            .lock()
            .expect("routes")
            .insert(path.into(), Route { body, cut: true });
    }

    /// Publishes a release as the newest: manifest, signature, archive.
    pub fn publish(&self, key: &TestKey, version: &str, archive: Vec<u8>) {
        let manifest = manifest(version, &archive);
        self.publish_raw(&key.sign(&manifest), &manifest);
        self.put(
            &format!("download/v{version}/{}", file_name(version)),
            archive,
        );
    }

    pub fn publish_raw(&self, signature: &[u8], manifest: &[u8]) {
        self.put(
            &format!("latest/download/{MANIFEST_NAME}"),
            manifest.to_vec(),
        );
        self.put(
            &format!("latest/download/{SIGNATURE_NAME}"),
            signature.to_vec(),
        );
    }

    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().expect("hits").clone()
    }

    pub fn feed(&self) -> aitvarasd::update::Feed {
        aitvarasd::update::Feed {
            base: self.base.clone(),
            allow_http: true,
        }
    }
}

/// A stand-in for the installed binary, in its own folder.
pub fn installed(dir: &std::path::Path, version: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("dir");
    let exe = bin.join("aitvarasd");
    std::fs::write(&exe, fake_binary(version)).expect("write");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let helper = bin.join("aitvaras-sandbox");
    std::fs::write(&helper, fake_helper(version)).expect("write");
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    exe
}
