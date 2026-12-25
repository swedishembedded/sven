// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The iris an agent turn consults over MCP (WK-008): its endpoint and an API
//! key of the dataset the target seeded. Each turn's `sven` reads a
//! configuration file with one MCP server, `iris`, whose tools the model
//! script calls as `iris-<tool>`; the file holds the key, so it is private to
//! the user and removed when the run ends.

use std::path::{Path, PathBuf};

/// Where to ask, and with which key.
#[derive(Debug, Clone)]
pub struct IrisMcp {
    /// The MCP endpoint of the isolated iris (`.../api/mcp`).
    pub url: String,
    /// A file holding one API key of the seeded dataset.
    pub key_file: PathBuf,
}

/// The configuration file of a run, removed when dropped.
pub struct IrisConfig {
    path: PathBuf,
}

impl IrisConfig {
    /// Writes the configuration of `iris` into `dir`.
    ///
    /// # Errors
    ///
    /// The endpoint is not an HTTP URL, the key cannot be read or is not one
    /// printable line, or the file cannot be written.
    pub fn write(iris: &IrisMcp, dir: &Path) -> Result<Self, String> {
        let url =
            reqwest::Url::parse(&iris.url).map_err(|e| format!("--iris-mcp {}: {e}", iris.url))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("--iris-mcp {} is not an http(s) URL", iris.url));
        }
        let key = std::fs::read_to_string(&iris.key_file)
            .map_err(|e| format!("--iris-key-file {}: {e}", iris.key_file.display()))?;
        let key = key.trim();
        if key.is_empty() || key.chars().any(char::is_control) || key.contains(' ') {
            return Err(format!(
                "--iris-key-file {} must hold one API key on one line",
                iris.key_file.display()
            ));
        }
        // JSON is YAML: the key is escaped by the encoder, never by hand.
        let config = serde_json::json!({
            "mcp_servers": {
                "iris": {
                    "transport": {
                        "type": "http",
                        "url": iris.url,
                        "headers": {"Authorization": format!("Bearer {key}")},
                    },
                    "tools": {"*": "allow"},
                }
            }
        });
        let path = dir.join("iris-mcp.yaml");
        write_private(&path, config.to_string().as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path })
    }

    /// The file a turn's `sven --config` reads.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for IrisConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Elsewhere the file has the rights of the directory it is made in.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iris(dir: &Path, key: &str) -> IrisMcp {
        let key_file = dir.join("key");
        std::fs::write(&key_file, key).unwrap();
        IrisMcp {
            url: "http://127.0.0.1:3100/api/mcp".into(),
            key_file,
        }
    }

    #[test]
    fn the_config_names_the_server_iris_with_the_key_and_is_private_and_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let config = IrisConfig::write(&iris(dir.path(), "k-123\n"), dir.path()).unwrap();
        let text = std::fs::read_to_string(config.path()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        let server = &parsed["mcp_servers"]["iris"];
        assert_eq!(server["transport"]["url"], "http://127.0.0.1:3100/api/mcp");
        assert_eq!(
            server["transport"]["headers"]["Authorization"],
            "Bearer k-123"
        );
        assert_eq!(server["tools"]["*"], "allow", "a headless turn never asks");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(config.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private to the user");
        }
        let path = config.path().to_path_buf();
        drop(config);
        assert!(!path.exists(), "the key does not outlive the run");
    }

    #[test]
    fn a_key_that_is_not_one_plain_line_is_refused_without_being_shown() {
        let dir = tempfile::tempdir().unwrap();
        for key in ["", "a b", "a\nb", "a\u{7}b"] {
            let error = IrisConfig::write(&iris(dir.path(), key), dir.path())
                .err()
                .expect("refused");
            assert!(error.contains("one API key"), "{error}");
            assert!(!error.contains("a b"), "{error}");
        }
        let mut other = iris(dir.path(), "k");
        other.url = "ftp://x".into();
        assert!(IrisConfig::write(&other, dir.path()).is_err());
    }
}
