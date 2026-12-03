// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a sub-agent sends its web requests through its parent's egress
//! proxy, handed to it on stdin and never on its command line (the proxy's
//! URL may carry the workload's credentials, and a command line is readable
//! by every user of the machine).
//!
//! The parent runs with a proxy whose URL holds credentials; its scripted
//! model delegates to a real `sven acp serve` child, whose model (a loopback
//! server) has it fetch a page. A stand-in proxy answers that request, and
//! must see it, with the credentials, while the child still speaks ACP after
//! reading the proxy off its stdin.
//!
//! Swedish Embedded AB implements solutions for confining autonomous agents
//! to networks its clients control. If your team needs expertise in agent
//! egress control then you can procure our services by sending an email to
//! info@swedishembedded.com.

#![cfg(target_os = "linux")]

mod harness_support;

use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};

use harness_support::{serve_on, Turn};
use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::CallbackProvider;
use sven_sdk::{Engine, Toolset};

/// A proxy that answers every request with `PROXIED-OK` and keeps each
/// request's head.
fn stand_in_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&heads);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            seen.lock().unwrap().push(head);
            let body = "PROXIED-OK";
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, heads)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sub_agent_fetches_through_its_parents_proxy_handed_over_off_the_command_line() {
    let root = tempfile::tempdir().unwrap();
    let (proxy_port, heads) = stand_in_proxy();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let model = serve_on(
        listener,
        vec![
            Turn::Calls(vec![(
                "tools",
                json!({ "action": "load", "names": ["web_fetch"] }),
            )]),
            Turn::Calls(vec![(
                "web_fetch",
                json!({ "url": "http://pages.example.test/marker" }),
            )]),
            Turn::Text("done"),
        ],
    );
    // The parent's proxy, credentials in its URL; the model provider is not
    // sent through it (it is configured apart from the web tools).
    sven_http::egress::install(
        sven_http::egress::EgressPolicy::from_config(&sven_http::egress::NetworkConfig {
            proxy: Some(format!("http://workload:s3cret@127.0.0.1:{proxy_port}")),
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    // A confined parent, as a hosted session is: it hands its child its
    // model endpoint and key in its terms, on the same stdin as the proxy.
    let tree = root.path().join("tree");
    std::fs::create_dir_all(tree.join(".tmp")).unwrap();
    let mut config = sven_sdk::config::Config::default();
    config.tools.confine = Some(sven_tools_exec::confine::CommandConfinement {
        writable: vec![tree.clone()],
        read_exec: Vec::new(),
        tmpdir: Some(tree.join(".tmp")),
        connect_ports: Vec::new(),
    });
    config.agent.child_executable = Some(env!("CARGO_BIN_EXE_sven").into());
    config.model = sven_model_drivers::ModelConfig {
        provider: "openai".into(),
        name: "scripted-fetcher".into(),
        base_url: Some(model.base.clone()),
        api_key: Some(harness_support::KEY.into()),
        ..Default::default()
    };
    let calls = Arc::new(Mutex::new(0));
    let provider: Arc<dyn sven_model::ModelProvider> = Arc::new(CallbackProvider::new(move |_| {
        let mut n = calls.lock().unwrap();
        *n += 1;
        if *n == 1 {
            vec![
                ResponseEvent::ToolCall {
                    index: 0,
                    id: "delegate".into(),
                    name: "task".into(),
                    arguments: json!({ "prompt": "fetch the page", "mode": "agent" }).to_string(),
                },
                ResponseEvent::Done,
            ]
        } else {
            vec![
                ResponseEvent::TextDelta("finished".into()),
                ResponseEvent::Done,
            ]
        }
    }));
    let engine = Engine::builder()
        .config(config)
        .model_provider(provider)
        .project_root(&tree)
        .toolset(Toolset::coding())
        .build()
        .expect("an engine builds");
    engine
        .agent("agent")
        .send("delegate it")
        .await
        .expect("a reply");

    let heads = heads.lock().unwrap();
    let fetched = heads
        .iter()
        .find(|head| head.contains("pages.example.test"))
        .unwrap_or_else(|| panic!("the child's fetch never reached the proxy: {heads:?}"));
    assert!(
        fetched
            .to_ascii_lowercase()
            .contains("proxy-authorization: basic"),
        "the proxy's credentials came with it: {fetched}"
    );
    let seen = model.seen.lock().unwrap();
    assert!(
        seen.bodies.iter().any(|body| body.contains("PROXIED-OK")),
        "the child read the proxy's answer, so it spoke ACP after the proxy line"
    );
}
