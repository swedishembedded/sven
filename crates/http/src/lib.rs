// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for lean, many-process agent
// deployments for its clients. If your team needs expertise in keeping
// networked Rust services small then you can procure our services by sending
// an email to info@swedishembedded.com.
//! The one way sven builds HTTP clients.
//!
//! TLS is rustls with its `ring` provider and nothing else: reqwest is built
//! without a provider of its own (`rustls-no-provider`), so the binary links
//! one crypto library rather than two, and every process installs `ring` as
//! its provider before the first client is built. [`client_builder`] does
//! that for sven's own clients; [`ensure_crypto_provider`] is for code that
//! has a library build clients itself (rmcp's sign-in, for one), and is
//! called before it.

#[cfg(not(target_arch = "wasm32"))]
pub mod egress;
#[cfg(not(target_arch = "wasm32"))]
pub mod public_net;
pub mod sse;

/// Installs `ring` as this process's TLS provider, once; later calls, and a
/// provider installed by someone else first, leave it as it is. Nothing to do
/// in a browser, where requests are the page's own `fetch`.
pub fn ensure_crypto_provider() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            // rustls 0.23.48 deprecates `ring`'s provider for lacking a
            // post-quantum key exchange, with no undeprecated way to build
            // it. The other provider, aws-lc-rs, compiles AWS-LC from C for
            // every target sven ships (musl, Windows, macOS), so the switch
            // is its own decision, recorded in .agents/roadmap/security.md.
            #[expect(deprecated, reason = "ring is sven's one TLS provider")]
            let provider = rustls::crypto::ring::default_provider();
            let _ = provider.install_default();
        });
    }
}

/// A client builder whose TLS provider is in place: the start of every HTTP
/// client sven builds, enforcing the installed [`egress`] policy (none by
/// default).
pub fn client_builder() -> reqwest::ClientBuilder {
    client_builder_resolving(None)
}

/// [`client_builder`], with `inner` resolving the names the egress policy
/// does not map: for a caller that restricts resolution further itself.
#[cfg(not(target_arch = "wasm32"))]
pub fn client_builder_resolving(
    inner: Option<std::sync::Arc<dyn reqwest::dns::Resolve>>,
) -> reqwest::ClientBuilder {
    match egress::installed() {
        Some(policy) => policy.apply(model_client_builder(), inner),
        None => model_client_builder(),
    }
}

/// In a browser requests are the page's own `fetch`; there is no policy.
#[cfg(target_arch = "wasm32")]
pub fn client_builder_resolving(_inner: Option<()>) -> reqwest::ClientBuilder {
    model_client_builder()
}

/// A client builder that ignores the egress policy: only for the model
/// provider's endpoint, which is configured separately (`providers`,
/// `model`). Everything else uses [`client_builder`]. It trusts, besides the
/// usual roots, the authorities [`trust_model_authorities`] added.
pub fn model_client_builder() -> reqwest::ClientBuilder {
    ensure_crypto_provider();
    let builder = reqwest::Client::builder();
    #[cfg(not(target_arch = "wasm32"))]
    let builder = model_authorities()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .fold(builder, |builder, authority| {
            builder.add_root_certificate(authority.clone())
        });
    builder
}

#[cfg(not(target_arch = "wasm32"))]
fn model_authorities() -> &'static std::sync::Mutex<Vec<reqwest::Certificate>> {
    static AUTHORITIES: std::sync::OnceLock<std::sync::Mutex<Vec<reqwest::Certificate>>> =
        std::sync::OnceLock::new();
    AUTHORITIES.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Trusts the certificate authorities in `pem` for every model endpoint
/// client built from now on ([`model_client_builder`]): for model servers an
/// embedding application started itself, behind a certificate authority of
/// its own (one it made for them and holds no other key under). Certificates
/// are still verified; this only adds roots, for the rest of the process.
/// Returns how many certificates were added.
///
/// # Errors
/// `pem` holds no certificate, or one that does not parse.
#[cfg(not(target_arch = "wasm32"))]
pub fn trust_model_authorities(pem: &[u8]) -> Result<usize, String> {
    let certificates = reqwest::Certificate::from_pem_bundle(pem)
        .map_err(|e| format!("model authorities: {e}"))?;
    if certificates.is_empty() {
        return Err("model authorities: the PEM holds no certificate".into());
    }
    let added = certificates.len();
    model_authorities()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(certificates);
    Ok(added)
}

/// An error and its causes as one line (`a: b: c`): reqwest's own text for a
/// failed request hides why (a refused destination, a failed lookup).
#[must_use]
pub fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        let part = next.to_string();
        if !text.contains(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        cause = next.source();
    }
    text
}

/// A client with reqwest's defaults and the TLS provider in place.
///
/// # Panics
///
/// Never in practice: building a client with no settings of its own fails
/// only when TLS cannot be set up at all, which the provider rules out.
#[must_use]
pub fn client() -> reqwest::Client {
    client_builder()
        .build()
        .expect("an HTTP client with default settings builds")
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    /// A client builds with no provider installed beforehand, as in a test
    /// or a program using sven's crates as a library.
    #[test]
    fn a_client_builds_without_anyone_installing_a_provider_first() {
        let _client = super::client();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }
}
