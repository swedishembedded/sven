// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Defence in depth against loading a server that is not a test target: the
//! company's staging and production hosts are refused by name. Infrastructure's
//! capacity driver holds the real guard; this one makes a mistaken command
//! line fail before a single instance starts.

/// Domains whose hosts, and every host under them, are never loaded.
pub const NEVER_LOADED: [&str; 5] = [
    "swedishembedded.com",
    "swedishembedded.net",
    "agentsven.com",
    "vemulator.com",
    "home.arpa",
];

/// Whether `server` may be loaded.
///
/// # Errors
///
/// `server` is not an http(s) address, or its host is one of
/// [`NEVER_LOADED`] or under one.
pub fn check_server(server: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(server)
        .map_err(|e| format!("{server} is not a server address: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{server} is not an http or https address"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("{server} names no host"))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    for domain in NEVER_LOADED {
        if host == domain || host.ends_with(&format!(".{domain}")) {
            return Err(format!(
                "{host} is under {domain}, which is never loaded (staging and production are not test targets)"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_server;

    #[test]
    fn the_companys_hosts_are_refused_however_they_are_spelled() {
        for server in [
            "https://swedishembedded.com",
            "https://app.swedishembedded.com/api",
            "https://APP.SwedishEmbedded.com.",
            "https://agentsven.com",
            "https://x.agentsven.com:8443",
            "https://vemulator.com",
            "https://swedishembedded.net",
            "http://gw.home.arpa:3000",
        ] {
            assert!(check_server(server).is_err(), "{server}");
        }
    }

    #[test]
    fn other_hosts_are_allowed_and_a_non_address_is_not() {
        for server in [
            "http://127.0.0.1:3000",
            "http://[::1]:3000",
            "http://10.0.0.7:3000",
            "https://notswedishembedded.com",
            "https://swedishembedded.com.example.org",
        ] {
            assert!(check_server(server).is_ok(), "{server}");
        }
        for server in ["", "127.0.0.1:3000", "ftp://127.0.0.1", "not a url"] {
            assert!(check_server(server).is_err(), "{server:?}");
        }
    }
}
