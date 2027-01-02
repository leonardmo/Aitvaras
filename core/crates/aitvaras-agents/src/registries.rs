//! The hosts sandboxed agents may reach besides their provider and GitHub. In a
//! file of its own, so that `scripts/word-lists.txt` lets the closed paths in
//! `sandbox.rs` grow and never this.

/// The package registries the same modes reach (D31), so installs and
/// builds work inside the sandbox: npm, PyPI, crates.io, Go's module proxy,
/// RubyGems, Maven Central and Homebrew's bottles. Publishing needs a
/// token, and those can't be read ([`DENIED`](crate::sandbox::DENIED)).
pub const REGISTRY_HOSTS: &[&str] = &[
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "proxy.golang.org",
    "sum.golang.org",
    "rubygems.org",
    "index.rubygems.org",
    "repo.maven.apache.org",
    "repo1.maven.org",
    "formulae.brew.sh",
    "ghcr.io",
    "pkg-containers.githubusercontent.com",
];
