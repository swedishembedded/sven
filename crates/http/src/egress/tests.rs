// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::model_client_builder;
use sven_test_support::http::{Response, Server};

fn policy(yaml_hosts: &[&str]) -> EgressPolicy {
    EgressPolicy::from_config(&NetworkConfig {
        allow_hosts: Some(yaml_hosts.iter().map(|s| (*s).to_string()).collect()),
        ..NetworkConfig::default()
    })
    .unwrap()
}

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn without_a_list_nothing_is_restricted() {
    let open = EgressPolicy::from_config(&NetworkConfig::default()).unwrap();
    assert!(open.check(&url("https://anywhere.test/")).is_ok());
}

#[test]
fn a_present_list_denies_everything_it_does_not_name() {
    let p = policy(&[
        "ntfy.sh",
        "*.paste.test",
        "api.test:8443",
        "[::1]:9000",
        "10.0.0.5",
    ]);
    for ok in [
        "https://ntfy.sh/topic",
        "http://NTFY.sh/x",
        "https://a.paste.test/",
        "https://x.y.paste.test/",
        "https://api.test:8443/rpc",
        "http://[::1]:9000/",
        "http://10.0.0.5:81/",
    ] {
        assert!(p.check(&url(ok)).is_ok(), "{ok} refused");
    }
    for denied in [
        "https://example.com/",
        "https://paste.test/",
        "https://evilntfy.sh/",
        "https://ntfy.sh.evil.test/",
        "https://api.test/",
        "http://127.0.0.1/",
        "http://2130706433/",
        "http://[::1]:9001/",
    ] {
        let why = p.check(&url(denied)).unwrap_err();
        assert!(
            why.contains("refused") && why.contains("network.allow_hosts"),
            "{why}"
        );
    }
    assert!(policy(&[]).check(&url("https://ntfy.sh/")).is_err());
}

#[test]
fn a_malformed_configuration_fails_at_startup() {
    let bad = |c: NetworkConfig| EgressPolicy::from_config(&c).unwrap_err();
    assert!(bad(NetworkConfig {
        allow_hosts: Some(vec!["https://x.test".into()]),
        ..Default::default()
    })
    .contains("allow_hosts"));
    assert!(bad(NetworkConfig {
        proxy: Some("socks5://h:1".into()),
        ..Default::default()
    })
    .contains("proxy"));
    assert!(bad(NetworkConfig {
        ca_bundle: Some("/nonexistent/ca.pem".into()),
        ..Default::default()
    })
    .contains("ca_bundle"));
    let empty = tempfile::NamedTempFile::new().unwrap();
    assert!(bad(NetworkConfig {
        ca_bundle: Some(empty.path().into()),
        ..Default::default()
    })
    .contains("no certificate"));
}

/// Answers every request with `reply`.
fn server(reply: &'static str) -> Server {
    Server::reply(Response::new(200).body(reply))
}

fn client(p: &EgressPolicy) -> reqwest::Client {
    p.apply(model_client_builder(), None).build().unwrap()
}

#[tokio::test]
async fn an_allowed_local_server_is_reached_and_everything_else_refused() {
    let upstream = server("hello");
    let addr = upstream.addr();
    let p = policy(&[&format!("127.0.0.1:{}", addr.port())]);
    let c = client(&p);
    let ok = c.get(format!("http://{addr}/a")).send().await.unwrap();
    assert_eq!(ok.text().await.unwrap(), "hello");
    assert_eq!(upstream.requests()[0].request_line(), "GET /a HTTP/1.1");

    // Another port on the same address, an IP literal and a name: all refused,
    // and the server never sees a connection.
    for target in [
        format!("http://127.0.0.1:{}/", addr.port().wrapping_add(1)),
        "http://localhost:1/".to_string(),
        "https://example.com/".to_string(),
    ] {
        let err = c.get(&target).send().await.unwrap_err();
        let text = crate::describe(&err);
        assert!(
            text.contains("refused") && text.contains("allow_hosts"),
            "{target}: {text}"
        );
    }
    assert_eq!(
        upstream.requests().len(),
        1,
        "only the allowed request arrived"
    );
}

#[tokio::test]
async fn a_redirect_out_of_the_list_is_refused() {
    let target = server("secret");
    let front =
        Server::reply(Response::new(302).header("location", format!("http://{}/", target.addr())));
    let front_addr = front.addr();
    let p = policy(&[&format!("127.0.0.1:{}", front_addr.port())]);
    let err = client(&p)
        .get(format!("http://{front_addr}/"))
        .send()
        .await
        .unwrap_err();
    assert!(crate::describe(&err).contains("refused"));
    assert!(target.requests().is_empty());
}

#[tokio::test]
async fn a_mapped_name_reaches_the_local_emulator() {
    let emulator = server("emulated");
    let addr = emulator.addr();
    let mut resolve = BTreeMap::new();
    resolve.insert("ntfy.sh".to_string(), "127.0.0.1".parse().unwrap());
    let p = EgressPolicy::from_config(&NetworkConfig {
        allow_hosts: Some(vec!["ntfy.sh".into()]),
        resolve,
        ..NetworkConfig::default()
    })
    .unwrap();
    let body = client(&p)
        .get(format!("http://ntfy.sh:{}/t", addr.port()))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "emulated");
}

#[tokio::test]
async fn allowed_requests_go_through_the_proxy_and_refused_ones_never_do() {
    let proxy = server("via proxy");
    let p = EgressPolicy::from_config(&NetworkConfig {
        allow_hosts: Some(vec!["emulated.test".into()]),
        proxy: Some(format!("http://{}", proxy.addr())),
        ..NetworkConfig::default()
    })
    .unwrap();
    let c = client(&p);
    let body = c
        .get("http://emulated.test/x")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "via proxy");
    assert_eq!(
        proxy.requests()[0].request_line(),
        "GET http://emulated.test/x HTTP/1.1"
    );
    assert!(c.get("http://other.test/").send().await.is_err());
    assert_eq!(
        proxy.requests().len(),
        1,
        "a refused destination reached the proxy"
    );
}

#[tokio::test]
async fn a_second_different_policy_cannot_be_installed() {
    // The only test in this binary that installs.
    install(policy(&["a.test"])).unwrap();
    install(policy(&["a.test"])).unwrap();
    assert!(install(policy(&["b.test"])).is_err());
    assert!(check(&url("https://a.test/")).is_ok());
    assert!(check(&url("https://b.test/")).is_err());
}
