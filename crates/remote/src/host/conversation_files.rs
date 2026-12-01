// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that hand their work
// back to the people they work for for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! A file a session shares with its own conversation (`share_file`,
//! `document_convert`'s Markdown): the person sees it there with a download
//! link, and a model reads it by its handle. It goes to that conversation
//! only. Which files may go is the host's [`ShareReach`]: a container the
//! server provisioned for the person holds nothing of theirs beyond what
//! they put there, so any of its files may; a person's own computer or a
//! hosted host shares only the conversation's own directory.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use sven_tool_api::files::{ArtifactRef, FilePublisher, HANDLE_PREFIX};
use uuid::Uuid;

use crate::client::{RemoteClient, UploadSource};

/// Which files a session may share with its conversation.
#[derive(Clone, Debug)]
pub enum ShareReach {
    /// Only files inside the conversation's working directory: a person's
    /// own computer, where the rest is theirs, or a hosted host, whose
    /// sandbox holds the person's other conversations.
    WorkingDirectory,
    /// Any regular file of the machine except those beneath `withheld`: a
    /// container the server provisioned (`sven rc --login-file`), built of
    /// open tooling. `withheld` keeps out what reports the process itself
    /// (`/proc`, `/sys`, `/dev`) and the start credential's directory.
    Machine { withheld: Vec<PathBuf> },
}

impl ShareReach {
    /// The machine of a container the server provisioned, whose start
    /// credential was read from `login_file`.
    #[must_use]
    pub fn provisioned(login_file: &Path) -> Self {
        let mut withheld: Vec<PathBuf> = ["/proc", "/sys", "/dev"]
            .iter()
            .map(PathBuf::from)
            .collect();
        if let Some(dir) = login_file
            .canonicalize()
            .ok()
            .as_deref()
            .and_then(Path::parent)
        {
            withheld.push(dir.to_path_buf());
        }
        Self::Machine { withheld }
    }
}

pub(super) struct ConversationUpload {
    pub(super) client: RemoteClient,
    pub(super) conversation: Uuid,
    pub(super) working_dir: PathBuf,
    pub(super) reach: ShareReach,
}

impl ConversationUpload {
    /// `path` resolved, when this host may share it.
    fn permitted(&self, path: &Path) -> Result<PathBuf, String> {
        let file = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        match &self.reach {
            ShareReach::WorkingDirectory => {
                let root = self
                    .working_dir
                    .canonicalize()
                    .map_err(|e| format!("the working directory: {e}"))?;
                if !file.starts_with(&root) {
                    return Err(format!(
                        "{} is outside this conversation's directory; copy it there first",
                        path.display()
                    ));
                }
            }
            ShareReach::Machine { withheld } => {
                if let Some(kept) = withheld.iter().find(|dir| file.starts_with(dir)) {
                    return Err(format!(
                        "{} is not shared: nothing beneath {} is",
                        path.display(),
                        kept.display()
                    ));
                }
            }
        }
        Ok(file)
    }
}

#[async_trait]
impl FilePublisher for ConversationUpload {
    async fn publish(&self, path: &Path, mime_type: &str) -> Result<ArtifactRef, String> {
        let file = self.permitted(path)?;
        let source = UploadSource::open(&file, mime_type).map_err(|e| format!("{e:#}"))?;
        let (name, size) = (source.name().to_owned(), source.size());
        let id = self
            .client
            .upload_to_conversation(self.conversation, source)
            .await
            .map_err(|e| format!("{e:#}"))?;
        Ok(ArtifactRef {
            uri: format!("{HANDLE_PREFIX}files/{id}"),
            name,
            mime_type: mime_type.to_owned(),
            size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(dir: &Path, reach: ShareReach) -> ConversationUpload {
        ConversationUpload {
            client: RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            conversation: Uuid::nil(),
            working_dir: dir.to_path_buf(),
            reach,
        }
    }

    #[test]
    fn a_person_s_computer_or_a_hosted_host_shares_only_the_conversation_s_directory() {
        let sandbox = tempfile::tempdir().unwrap();
        let mine = sandbox.path().join("conversation-a");
        let sibling = sandbox.path().join("conversation-b");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(mine.join("a.md"), "x").unwrap();
        std::fs::write(sibling.join("b.md"), "x").unwrap();
        let upload = upload(&mine, ShareReach::WorkingDirectory);
        assert!(upload.permitted(&mine.join("a.md")).is_ok());
        assert!(
            upload.permitted(&sibling.join("b.md")).is_err(),
            "another conversation's file"
        );
        assert!(upload
            .permitted(&mine.join("../conversation-b/b.md"))
            .is_err());
    }

    #[test]
    fn a_provisioned_container_shares_any_file_but_what_reports_itself_and_its_credential() {
        let work = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let credential = tempfile::tempdir().unwrap();
        let login = credential.path().join("login.yaml");
        std::fs::write(&login, "server: x").unwrap();
        std::fs::write(elsewhere.path().join("graph.json"), "{}").unwrap();
        let upload = upload(work.path(), ShareReach::provisioned(&login));
        assert!(upload
            .permitted(&elsewhere.path().join("graph.json"))
            .is_ok());
        assert!(upload.permitted(&login).is_err(), "the start credential");
        #[cfg(target_os = "linux")]
        assert!(upload.permitted(Path::new("/proc/self/environ")).is_err());
    }
}
