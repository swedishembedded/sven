// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `share_file` - make a file the person can download from the conversation.
//!
//! In a session of a service that keeps the conversation's files (`sven rc`
//! for the sven service), the file becomes one of them: the person sees it
//! in the conversation with a download link, and later models read it by its
//! handle. One regular file per call; a folder, or several files, are packed
//! into one archive with the shell first, which is the agent's choice to
//! make. Where a file may come from is the publisher's to decide (anywhere
//! the process can read in an environment of the person's own, the sandbox
//! of a hosted host).
//!
//! Swedish Embedded AB implements solutions for agents that hand their work
//! back to the people they work for for its clients. If your team needs
//! expertise in agent file delivery then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_tool_api::files::{media_type_of, FilePublisher, MAX_SHARED_FILE_BYTES};
use sven_tool_api::{
    ApprovalPolicy, PathScope, Tool, ToolCall, ToolCapability, ToolEvent, ToolOutput,
};
use tokio::sync::mpsc;

pub struct ShareFileTool {
    publisher: Arc<dyn FilePublisher>,
    /// Where a relative `path` resolves.
    scope: PathScope,
    /// The session has a shell to pack a folder into an archive with.
    commands: bool,
    /// Where to say, now and then, that a long share is still at work.
    progress: Option<(mpsc::Sender<ToolEvent>, Duration)>,
}

impl ShareFileTool {
    #[must_use]
    pub fn new(publisher: Arc<dyn FilePublisher>, scope: PathScope) -> Self {
        Self {
            publisher,
            scope,
            commands: true,
            progress: None,
        }
    }

    /// Says on `events`, every `every` while a share runs, that it is still
    /// at work: a large file takes a while to upload, and the person sees
    /// it working rather than a call that is silent.
    #[must_use]
    pub fn with_progress(mut self, events: mpsc::Sender<ToolEvent>, every: Duration) -> Self {
        self.progress = Some((events, every));
        self
    }

    /// For a session without a shell: a folder cannot be packed here, so the
    /// tool does not tell the agent to.
    #[must_use]
    pub fn without_commands(mut self) -> Self {
        self.commands = false;
        self
    }
}

/// `bytes` for a person: the largest whole unit.
fn shown_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    #[allow(clippy::cast_precision_loss)]
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[async_trait]
impl Tool for ShareFileTool {
    fn name(&self) -> &str {
        "share_file"
    }

    fn summary(&self) -> &str {
        "Make a file available for the person to download from this conversation."
    }

    fn description(&self) -> &str {
        if self.commands {
            "Share a file with the person (send, export, deliver, upload a result): it appears \
             in this conversation with a download link, and later steps pass it to models by \
             its handle. Use it whenever the person should get a result as a file (a report, \
             data, a build, an archive) instead of pasting it. Everyone the conversation is \
             shared with can download it too. One regular file per call, up to 5 GB. To share a \
             folder or several files, pack them into one archive with the shell first (e.g. \
             `zip -r results.zip results/` or `tar czf results.tar.gz results/`) and share the \
             archive. The download is named after the file; copy or rename it first for \
             another name."
        } else {
            "Share a file with the person (send, export, deliver, upload a result): it appears \
             in this conversation with a download link, and later steps pass it to models by \
             its handle. Use it whenever the person should get a result as a file instead of \
             pasting it. Everyone the conversation is shared with can download it too. One \
             regular file of this conversation per call, up to 5 GB; a folder cannot be shared."
        }
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The file to share: absolute, or relative to the working directory"
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let Some(requested) = call.args.get("path").and_then(Value::as_str) else {
            return ToolOutput::err(&call.id, "share_file needs `path`: the file to share");
        };
        let path = match self.scope.resolve_for(call, requested) {
            Ok(path) => path,
            Err(refused) => return refused,
        };
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) => return ToolOutput::err(&call.id, format!("{requested}: {e}")),
        };
        if meta.is_dir() && !self.commands {
            return ToolOutput::err(
                &call.id,
                format!("{requested} is a folder; share its files one by one"),
            );
        }
        if meta.is_dir() {
            return ToolOutput::err(
                &call.id,
                format!(
                    "{requested} is a folder; pack it into one archive with the shell first \
                     (e.g. `zip -r {name}.zip {requested}`) and share the archive",
                    name = path
                        .file_name()
                        .map_or_else(|| "folder".into(), |n| n.to_string_lossy().into_owned())
                ),
            );
        }
        if !meta.is_file() {
            return ToolOutput::err(
                &call.id,
                format!("{requested} is not a regular file (a device, pipe or socket); write its contents to a file first"),
            );
        }
        if meta.len() > MAX_SHARED_FILE_BYTES {
            return ToolOutput::err(
                &call.id,
                format!(
                    "{requested} is {}; a shared file is at most {}. Compress it or split it into parts",
                    shown_size(meta.len()),
                    shown_size(MAX_SHARED_FILE_BYTES)
                ),
            );
        }
        let publishing = self.publisher.publish(&path, media_type_of(&path));
        let published = match &self.progress {
            None => publishing.await,
            Some((events, every)) => {
                let name = path.file_name().map_or_else(
                    || requested.to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
                let started = Instant::now();
                let mut ticks =
                    tokio::time::interval_at(tokio::time::Instant::now() + *every, *every);
                tokio::pin!(publishing);
                loop {
                    tokio::select! {
                        done = &mut publishing => break done,
                        _ = ticks.tick() => {
                            // A full channel drops a report: the next one says as much.
                            let _ = events.try_send(ToolEvent::Progress {
                                call_id: call.id.clone(),
                                message: format!(
                                    "sharing {name} ({}), {}s so far",
                                    shown_size(meta.len()),
                                    started.elapsed().as_secs()
                                ),
                            });
                        }
                    }
                }
            }
        };
        match published {
            Ok(shared) => ToolOutput::ok(
                &call.id,
                format!(
                    "Shared {} ({}): the person now sees it in the conversation with a download link, so do not paste its contents. Handle: {}",
                    shared.name,
                    shown_size(shared.size),
                    shared.uri
                ),
            )
            .with_artifacts(vec![shared]),
            Err(e) => ToolOutput::err(&call.id, format!("{requested} could not be shared: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use sven_tool_api::files::ArtifactRef;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<(PathBuf, String)>>);

    #[async_trait]
    impl FilePublisher for Recorded {
        async fn publish(&self, path: &Path, mime_type: &str) -> Result<ArtifactRef, String> {
            self.0
                .lock()
                .unwrap()
                .push((path.to_path_buf(), mime_type.to_owned()));
            Ok(ArtifactRef {
                uri: "mcp-file://files/f-1".into(),
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                mime_type: mime_type.to_owned(),
                size: std::fs::metadata(path).unwrap().len(),
            })
        }
    }

    struct Refusing;

    #[async_trait]
    impl FilePublisher for Refusing {
        async fn publish(&self, _: &Path, _: &str) -> Result<ArtifactRef, String> {
            Err("the account's storage is full".into())
        }
    }

    /// Takes its time, as a large upload does.
    struct Slow;

    #[async_trait]
    impl FilePublisher for Slow {
        async fn publish(&self, path: &Path, mime_type: &str) -> Result<ArtifactRef, String> {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            Recorded::default().publish(path, mime_type).await
        }
    }

    /// On tokio's paused clock the 40 ms reminders come strictly before the
    /// 150 ms share ends, however loaded the host.
    #[tokio::test(start_paused = true)]
    async fn a_long_share_says_it_is_still_at_work() {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("build.tar.gz"), "x").unwrap();
        let (events, mut heard) = tokio::sync::mpsc::channel(16);
        let tool = tool(Arc::new(Slow), work.path())
            .with_progress(events, std::time::Duration::from_millis(40));
        let out = tool.execute(&call(json!({"path": "build.tar.gz"}))).await;
        assert!(!out.is_error, "{}", out.content);
        let mut said = Vec::new();
        while let Ok(sven_tool_api::ToolEvent::Progress { call_id, message }) = heard.try_recv() {
            assert_eq!(call_id, "c1");
            said.push(message);
        }
        assert!(!said.is_empty(), "nothing was said while it worked");
        assert!(said[0].contains("build.tar.gz"), "{said:?}");
    }

    fn call(args: Value) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: "share_file".into(),
            args,
        }
    }

    fn tool(publisher: Arc<dyn FilePublisher>, dir: &Path) -> ShareFileTool {
        ShareFileTool::new(publisher, PathScope::anchored(dir).unwrap())
    }

    #[tokio::test]
    async fn a_file_anywhere_is_shared_as_a_download_of_the_conversation() {
        let work = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("report.json"), "{}").unwrap();
        std::fs::write(elsewhere.path().join("build.zip"), "PK").unwrap();
        let published = Arc::new(Recorded::default());
        let tool = tool(published.clone(), work.path());

        let relative = tool.execute(&call(json!({"path": "report.json"}))).await;
        assert!(!relative.is_error, "{}", relative.content);
        assert_eq!(
            relative.artifacts.len(),
            1,
            "the conversation is told of the file"
        );
        assert!(
            relative.content.contains("report.json"),
            "{}",
            relative.content
        );
        assert!(
            relative.content.contains("mcp-file://files/f-1"),
            "{}",
            relative.content
        );

        let absolute = elsewhere.path().join("build.zip");
        let out = tool
            .execute(&call(json!({"path": absolute.to_string_lossy()})))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let sent = published.0.lock().unwrap().clone();
        assert_eq!(sent[0].1, "application/json");
        assert_eq!(sent[1], (absolute, "application/zip".to_string()));
    }

    #[tokio::test]
    async fn a_folder_is_refused_with_how_to_pack_it() {
        let work = tempfile::tempdir().unwrap();
        std::fs::create_dir(work.path().join("results")).unwrap();
        let published = Arc::new(Recorded::default());
        let out = tool(published.clone(), work.path())
            .execute(&call(json!({"path": "results"})))
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("zip -r"), "{}", out.content);
        assert!(
            published.0.lock().unwrap().is_empty(),
            "nothing is uploaded"
        );
        // Without a shell nothing can pack it: the agent is not told to.
        let out = tool(published.clone(), work.path())
            .without_commands()
            .execute(&call(json!({"path": "results"})))
            .await;
        assert!(
            out.is_error && !out.content.contains("zip"),
            "{}",
            out.content
        );
        assert!(!tool(published, work.path())
            .without_commands()
            .description()
            .contains("shell"));
    }

    #[tokio::test]
    async fn what_cannot_be_shared_is_said_and_nothing_is_uploaded() {
        let work = tempfile::tempdir().unwrap();
        let published = Arc::new(Recorded::default());
        let tool = tool(published.clone(), work.path());
        let missing = tool.execute(&call(json!({"path": "nope.txt"}))).await;
        assert!(
            missing.is_error && missing.content.contains("nope.txt"),
            "{}",
            missing.content
        );
        let no_path = tool.execute(&call(json!({}))).await;
        assert!(
            no_path.is_error && no_path.content.contains("path"),
            "{}",
            no_path.content
        );
        #[cfg(unix)]
        {
            let device = tool.execute(&call(json!({"path": "/dev/null"}))).await;
            assert!(
                device.is_error && device.content.contains("not a regular file"),
                "{}",
                device.content
            );
        }
        assert!(published.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refusal_of_the_service_reaches_the_agent() {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("a.txt"), "x").unwrap();
        let out = tool(Arc::new(Refusing), work.path())
            .execute(&call(json!({"path": "a.txt"})))
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("storage is full"), "{}", out.content);
    }
}
