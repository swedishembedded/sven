// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use async_trait::async_trait;
use serde_json::{json, Value};

use sven_hsm::ToolCapability;

use sha2::{Digest, Sha256};
use sven_tool_api::params::{opt_u64, require_str};
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolDisplay, ToolOutput};
use sven_tool_api::{OpenError, OpenMode, PathScope};
use sven_vocab::FileVersion;

/// Default number of lines returned when the caller does not specify a limit.
/// Kept small to avoid flooding the model context on the first read; the agent
/// can paginate with offset + limit to get more.
const DEFAULT_LINE_LIMIT: usize = 200;

/// Byte ceiling of one page, applied in addition to the line limit. Whichever
/// constraint is hit first ends the page, at a line boundary, and the notice
/// names the line to continue from. 64 KB ≈ 16,000 tokens, given when the
/// model asks for that many lines.
const MAX_BYTES: usize = 64_000;

/// What the model is told; images are mentioned only where they are decoded.
macro_rules! description {
    ($images:literal) => {
        concat!(
            "Read a file as L{n}:content lines (1-indexed; strip the L{n}: prefix before\n",
            "reusing a line). Binary files come back as Intel HEX, 16 bytes per line, and\n",
            "offset/limit then count HEX lines.",
            $images,
            "\nA reply that stops early names the next offset. Read only the region you need."
        )
    };
}

#[cfg(feature = "media")]
const DESCRIPTION: &str =
    description!(" Images (png/jpg/gif/webp/bmp/tiff) come back as a base64 data URL.");
#[cfg(not(feature = "media"))]
const DESCRIPTION: &str = description!("");

/// The `read_file` tool. Its paths resolve through the [`PathScope`] it is built
/// with; [`Default`] is unconfined.
#[derive(Clone, Debug, Default)]
pub struct ReadFileTool {
    scope: PathScope,
}

impl ReadFileTool {
    /// Resolves its paths through `scope`.
    #[must_use]
    pub fn new(scope: PathScope) -> Self {
        Self { scope }
    }
}

#[async_trait]
impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn summary(&self) -> &str {
        "Read a file's contents or a line range of it; images are read as images."
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path"
                },
                "offset": {
                    "type": "integer",
                    "description": "First line, 1-indexed (default 1)"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum lines (default 200)"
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
        let path = match require_str(call, "path") {
            Ok(p) => p.to_string(),
            Err(e) => return e,
        };
        let offset = opt_u64(call, "offset").unwrap_or(1) as usize;
        let limit = opt_u64(call, "limit").unwrap_or(DEFAULT_LINE_LIMIT as u64) as usize;

        // Opened once, here: every later use is of this descriptor, never of
        // the name again (see `PathScope::open`).
        //
        // When a workflow runs from a project sub-directory but references a
        // file relative to a workspace root one level up, an unconfined scope
        // tries ascending the directory tree to find the file automatically.
        //
        // Example: <workspace>/<project>/.cursor/knowledge/foo.md fails →
        //          <workspace>/.cursor/knowledge/foo.md is tried automatically.
        //
        // Never under a confined scope: the sibling it finds was not the path
        // that was checked, and may lie outside the root.
        let (file, resolved_note) = match self.scope.open(&path, OpenMode::Read) {
            Ok(f) => (f, None),
            Err(e) => {
                let found = match (&e, self.scope.root()) {
                    (OpenError::Io(_), None) => ascend_to_find(&path),
                    _ => None,
                };
                match found.and_then(|p| std::fs::File::open(&p).ok().map(|f| (f, p))) {
                    Some((f, found)) => {
                        (f, Some(format!("note: resolved to {}\n", found.display())))
                    }
                    None => return e.into_output(call, "read error"),
                }
            }
        };

        // ── Image files ───────────────────────────────────────────────────────
        // Returned as multimodal base64 data URLs; bypass all text/binary logic.
        // Without `media` an image is a binary file like any other.
        let ext = std::path::Path::new(&path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        #[cfg(feature = "media")]
        {
            if sven_image::is_image_extension(ext) {
                let Ok(raw) = read_all(file).await else {
                    return ToolOutput::err(&call.id, "failed to read image");
                };
                return match sven_image::load_image_bytes(&raw, std::path::Path::new(&path)) {
                    Ok(img) => {
                        let data_url = img.into_data_url();
                        ToolOutput::with_parts(
                            &call.id,
                            vec![
                                sven_tool_api::ToolOutputPart::Text(format!("Image file: {path}")),
                                sven_tool_api::ToolOutputPart::Image(data_url),
                            ],
                        )
                    }
                    Err(e) => ToolOutput::err(&call.id, format!("failed to read image: {e}")),
                };
            }
        }

        // ── Read raw bytes ────────────────────────────────────────────────────
        let modified_ms = modified_ms(&file);
        let bytes = match read_all(file).await {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(&call.id, format!("read error: {e}")),
        };
        // CTX-5: the record of the result names the version it was read
        // from, so a later recall can tell it from the file as it is then.
        let version = FileVersion {
            path: path.clone(),
            sha256: Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            bytes: bytes.len() as u64,
            modified_ms,
        };

        // ── Binary detection ──────────────────────────────────────────────────
        // Known binary extensions are rejected immediately without reading.
        // For other files, a byte-content sample determines binary vs text.
        // Binary files are rendered as Intel HEX so the agent can inspect them.
        if is_binary_extension(ext) || has_binary_content(&bytes) {
            let ihex_lines = to_ihex_lines(&bytes);
            let total = ihex_lines.len();
            let start = offset.saturating_sub(1);
            let slice: Vec<&str> = ihex_lines
                .iter()
                .skip(start)
                .take(limit)
                .map(String::as_str)
                .collect();
            let last = start + slice.len();
            let mut content =
                format!(
                "note: binary file ({} bytes) rendered as Intel HEX ({} lines, 16 bytes/line)\n{}",
                bytes.len(), total, slice.join("\n")
            );
            if last < total {
                content.push_str(&format!(
                    "\n...[{} more lines - showing L{}-L{} of {}; use offset={} to continue]",
                    total - last,
                    offset,
                    offset + slice.len() - 1,
                    total,
                    last + 1
                ));
            }
            if let Some(note) = resolved_note {
                content = format!("{}{}", note, content);
            }
            return ToolOutput::ok(&call.id, content).with_file_version(version);
        }

        // ── Text file ─────────────────────────────────────────────────────────
        let text = String::from_utf8_lossy(&bytes);
        let start = offset.saturating_sub(1);
        let all_lines: Vec<&str> = text.lines().collect();
        let total = all_lines.len();

        // Collect lines up to both the line limit and the byte cap.
        let mut selected: Vec<String> = Vec::new();
        let mut byte_count: usize = 0;
        let mut truncated_by_bytes = false;
        for (i, line) in all_lines.iter().enumerate().skip(start).take(limit) {
            let line_bytes = line.len() + 1; // +1 for the newline
                                             // A page is never empty: a line longer than the page is its page.
            if byte_count + line_bytes > MAX_BYTES && !selected.is_empty() {
                truncated_by_bytes = true;
                break;
            }
            selected.push(format!("L{}:{}", i + 1, line));
            byte_count += line_bytes;
        }

        let last_shown = start + selected.len();
        let mut content = selected.join("\n");

        if last_shown < total {
            let reason = if truncated_by_bytes {
                format!("byte limit ({} B) reached", MAX_BYTES)
            } else {
                format!("{} more lines", total - last_shown)
            };
            content.push_str(&format!(
                "\n...[{} - showing L{}-L{} of {}; use offset={} to continue]",
                reason,
                offset,
                offset + selected.len().saturating_sub(1),
                total,
                last_shown + 1
            ));
        }

        if let Some(note) = resolved_note {
            content = format!("{}{}", note, content);
        }

        ToolOutput::ok(&call.id, content).with_file_version(version)
    }
}

/// When `file` was last modified, in milliseconds since the Unix epoch, if
/// the file system says.
fn modified_ms(file: &std::fs::File) -> Option<u64> {
    let modified = file.metadata().ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// All of `file`, read without blocking the executor.
async fn read_all(file: std::fs::File) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::new();
    tokio::fs::File::from_std(file)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

// ── Binary detection ──────────────────────────────────────────────────────────

/// Returns `true` for extensions that are always binary and never useful to
/// read as text.  This is a fast-path that avoids reading the file at all.
fn is_binary_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        // Object / library / executable
        "o" | "a" | "so" | "elf" | "exe" | "dll" | "wasm" | "pdb" |
        // Archives / compressed
        "zip" | "gz" | "tar" | "bz2" | "xz" | "7z" | "zst" |
        // Firmware / ROM images
        "bin" | "img" | "rom" | "fw" | "srec" | "s19" | "mot" |
        // Python / JVM bytecode
        "pyc" | "pyo" | "class" | "jar" | "war" |
        // Office documents
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" |
        // Build artefacts
        "obj" | "lib"
    )
}

/// Samples up to 4096 bytes of `bytes` to decide if the content is binary.
///
/// Rules (same heuristic as opencode / git):
/// - Any null byte (`0x00`) → binary.
/// - More than 30% non-printable bytes (outside TAB/LF/CR/space..~) → binary.
fn has_binary_content(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    if sample.contains(&0u8) {
        return true;
    }
    let non_printable = sample
        .iter()
        .filter(|&&b| b < 9 || (b > 13 && b < 32))
        .count();
    non_printable * 100 / sample.len() > 30
}

// ── Intel HEX generation ──────────────────────────────────────────────────────

/// Convert raw bytes to Intel HEX lines.
///
/// Each data record holds 16 bytes.  An Extended Linear Address (ELA) record
/// is emitted whenever the upper 16 bits of the address change, allowing
/// files larger than 64 KB to be represented correctly.  The last line is
/// always the EOF record `:00000001FF`.
///
/// Addresses start at 0x00000000.  For `.bin` files this is the natural load
/// address; for `.elf` files the agent should note that file offsets ≠ virtual
/// addresses (use `readelf` / `objdump` if VMA matters).
fn to_ihex_lines(data: &[u8]) -> Vec<String> {
    const BPL: usize = 16; // bytes per data record line
    let mut lines: Vec<String> = Vec::with_capacity(data.len() / BPL + 2);
    let mut cur_seg = usize::MAX; // force ELA record on first iteration

    for (i, chunk) in data.chunks(BPL).enumerate() {
        let addr = i * BPL;
        let seg = addr >> 16;

        // Extended Linear Address record - emitted when the 64 KB segment changes.
        if seg != cur_seg {
            cur_seg = seg;
            let hi = (seg >> 8) as u8;
            let lo = (seg & 0xFF) as u8;
            // Checksum: two's complement of (byte_count=02, addr_hi=00, addr_lo=00,
            // record_type=04, data_hi, data_lo).
            let cs = (0u8)
                .wrapping_add(2)
                .wrapping_add(4)
                .wrapping_add(hi)
                .wrapping_add(lo);
            let cs = (!cs).wrapping_add(1);
            lines.push(format!(":02000004{:02X}{:02X}{:02X}", hi, lo, cs));
        }

        let a16 = (addr & 0xFFFF) as u16;
        let n = chunk.len() as u8;
        // Accumulate checksum: byte_count + addr_hi + addr_lo + record_type(00) + data bytes.
        let mut cs = n
            .wrapping_add((a16 >> 8) as u8)
            .wrapping_add((a16 & 0xFF) as u8);
        let data_hex: String = chunk
            .iter()
            .map(|b| {
                cs = cs.wrapping_add(*b);
                format!("{:02X}", b)
            })
            .collect();
        cs = (!cs).wrapping_add(1);
        lines.push(format!(":{:02X}{:04X}00{}{:02X}", n, a16, data_hex, cs));
    }

    lines.push(":00000001FF".to_string()); // EOF record
    lines
}

// ── Path ascent helper ────────────────────────────────────────────────────────

/// For an absolute path that does not exist, try removing one "middle"
/// component at a time to find the file at an ancestor level.
///
/// Given `/A/B/C/D/file.txt` this tries all single-component drops:
///   drop index 1 → `/A/C/D/file.txt`
///   drop index 2 → `/A/B/D/file.txt`
///   drop index 3 → `/A/B/C/file.txt`
///
/// Then double-drops (two consecutive components removed), up to a depth cap.
///
/// Returns the first candidate that exists on disk, or `None`.
///
/// This handles the common workspace layout where a tool runs from a git
/// repository (`/workspace/project/`) but references files relative to the
/// workspace root (`/workspace/.cursor/knowledge/`).  The extra `project`
/// component is detected and removed automatically.
fn ascend_to_find(path: &str) -> Option<std::path::PathBuf> {
    use std::path::{Component, Path};

    // Opt-out for sandboxed hosts with their own fs jail: ascent
    // resolves a requested path to a *different*, component-dropped sibling
    // that may live outside a jail whose check only validated the requested
    // string. When `SVEN_NO_PATH_ASCENT` is set, read exactly what was asked
    // for and nothing else.
    if std::env::var_os("SVEN_NO_PATH_ASCENT").is_some() {
        return None;
    }

    let p = Path::new(path);

    // Only apply to absolute paths that do not already exist.
    if !p.is_absolute() || p.exists() {
        return None;
    }

    let parts: Vec<Component> = p.components().collect();
    // Need at least: RootDir + 2 dirs + filename to have anything to drop.
    if parts.len() < 4 {
        return None;
    }

    // Cap the path depth to bound the file system stats on exotic paths: two
    // passes, so at most about twice the depth. The cap is generous because a
    // workspace under a deep checkout or temporary directory is ordinary and
    // must not lose ascent for living deep.
    const MAX_DEPTH: usize = 64;
    if parts.len() > MAX_DEPTH {
        return None;
    }

    // Pass 1: drop one component at any middle position (index 1..len-1).
    // Do not drop index 0 (RootDir) or the final component (filename).
    for drop_at in 1..parts.len() - 1 {
        let candidate: std::path::PathBuf = parts[..drop_at]
            .iter()
            .chain(parts[drop_at + 1..].iter())
            .collect();
        if candidate.exists() {
            return Some(candidate);
        }
    }

    // Pass 2: drop two consecutive components at any middle position.
    for drop_at in 1..parts.len().saturating_sub(2) {
        let candidate: std::path::PathBuf = parts[..drop_at]
            .iter()
            .chain(parts[drop_at + 2..].iter())
            .collect();
        if candidate.exists() {
            return Some(candidate);
        }
    }

    None
}

impl ToolDisplay for ReadFileTool {
    fn display_name(&self) -> &str {
        "Read"
    }
    fn icon(&self) -> &str {
        "📖"
    }
    fn category(&self) -> &str {
        "file"
    }
    fn collapsed_summary(&self, args: &serde_json::Value) -> String {
        sven_tool_api::tool_summary::tool_smart_summary("read_file", args)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use sven_tool_api::tool::{Tool, ToolCall, ToolOutputPart};

    fn call(args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "r1".into(),
            name: "read_file".into(),
            args,
        }
    }

    /// A scratch file unique to this process and call. The temp root comes
    /// from the environment (`TMPDIR`, honoured by `std::env::temp_dir`), never
    /// a hardcoded `/tmp`, so the suite also runs where `/tmp` is absent or
    /// read-only and inside a per-test sandbox.
    fn tmp_file(content: &str) -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CTR: AtomicU32 = AtomicU32::new(0);
        let n = CTR.fetch_add(1, Ordering::Relaxed);
        let path = scratch_path(&format!(
            "sven_read_file_test_{}_{n}.txt",
            std::process::id()
        ));
        std::fs::write(&path, content).unwrap();
        path
    }

    /// `<temp root>/<name>` as an owned `String`, for the tests that build their
    /// own scratch file rather than going through [`tmp_file`].
    fn scratch_path(name: &str) -> String {
        std::env::temp_dir()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    /// A 1×1 red PNG.
    const MINIMAL_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// An image comes back as an image only from a build that decodes one
    /// (`media`), and the description promises exactly that; without it the
    /// file is binary like any other.
    #[tokio::test]
    async fn an_image_is_an_image_exactly_when_media_is_built_in() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        std::fs::write(&png, MINIMAL_PNG).unwrap();
        let tool = ReadFileTool::default();
        let out = tool
            .execute(&call(json!({"path": png.display().to_string()})))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let is_image = out
            .parts
            .iter()
            .any(|p| matches!(p, ToolOutputPart::Image(_)));
        assert_eq!(is_image, cfg!(feature = "media"), "{}", out.content);
        assert_eq!(
            tool.description().contains("Images"),
            cfg!(feature = "media")
        );
    }

    /// CTX-5: a read names the version of the file it read, even when it
    /// shows only part of it.
    #[tokio::test]
    async fn a_read_names_the_version_of_the_file_it_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "alpha\nbeta\n").unwrap();
        let path = path.display().to_string();
        let out = ReadFileTool::default()
            .execute(&call(json!({"path": path, "limit": 1})))
            .await;
        let file = out.record.and_then(|r| r.file).expect("a file version");
        assert_eq!(file.path, path);
        assert_eq!(file.bytes, 11);
        assert_eq!(
            file.sha256,
            "e49c81e2d2f84e259d40e2fb8192f3bcd198b355184845d76d8f58807d0d78ee"
        );
        assert!(file.modified_ms.is_some());
    }

    // ── Basic text reading ────────────────────────────────────────────────────

    #[tokio::test]
    async fn reads_file_with_line_numbers() {
        let path = tmp_file("alpha\nbeta\ngamma\n");
        let t = ReadFileTool::default();
        let out = t.execute(&call(json!({"path": path}))).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("L1:alpha"));
        assert!(out.content.contains("L2:beta"));
        assert!(out.content.contains("L3:gamma"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn offset_and_limit_work() {
        let path = tmp_file("line1\nline2\nline3\nline4\nline5\n");
        let t = ReadFileTool::default();
        let out = t
            .execute(&call(json!({
                "path": path,
                "offset": 2,
                "limit": 2
            })))
            .await;
        assert!(!out.is_error);
        assert!(out.content.contains("L2:line2"));
        assert!(out.content.contains("L3:line3"));
        assert!(!out.content.contains("L1:"));
        assert!(!out.content.contains("L4:"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn missing_file_is_error() {
        let t = ReadFileTool::default();
        let out = t
            .execute(&call(json!({"path": "sven_no_such_file_xyz.txt"})))
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("read error"));
    }

    #[tokio::test]
    async fn missing_file_path_is_error() {
        let t = ReadFileTool::default();
        let out = t.execute(&call(json!({}))).await;
        assert!(out.is_error);
        assert!(out.content.contains("missing required parameter 'path'"));
    }

    // ── Pagination notice ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn pagination_notice_when_more_lines_exist() {
        // 5 lines, read only 2 → expect a "more lines" notice
        let path = tmp_file("a\nb\nc\nd\ne\n");
        let t = ReadFileTool::default();
        let out = t.execute(&call(json!({"path": path, "limit": 2}))).await;
        assert!(!out.is_error);
        assert!(
            out.content.contains("offset=3"),
            "should suggest next offset: {}",
            out.content
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn no_pagination_notice_when_all_lines_shown() {
        let path = tmp_file("x\ny\n");
        let t = ReadFileTool::default();
        let out = t.execute(&call(json!({"path": path, "limit": 200}))).await;
        assert!(!out.is_error);
        assert!(
            !out.content.contains("offset="),
            "should not paginate: {}",
            out.content
        );
        let _ = std::fs::remove_file(&path);
    }

    // ── Byte cap ──────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn byte_cap_truncates_before_line_limit() {
        // 2000 lines × 50 bytes each = 100 KB > MAX_BYTES (64 KB)
        let line = "x".repeat(49); // 49 chars + newline = 50 bytes
        let content: String = (0..2000).map(|_| format!("{}\n", line)).collect();
        let path = tmp_file(&content);
        let t = ReadFileTool::default();
        // Request 2000 lines but byte cap should kick in first
        let out = t.execute(&call(json!({"path": path, "limit": 2000}))).await;
        assert!(!out.is_error);
        assert!(
            out.content.contains("byte limit"),
            "should mention byte limit: {}",
            out.content
        );
        // Should have fewer than 2000 lines
        let l_count = out.content.lines().filter(|l| l.starts_with('L')).count();
        assert!(
            l_count < 2000,
            "should be fewer than 2000 lines: got {}",
            l_count
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn a_page_the_model_asks_for_may_be_as_long_as_64_kb() {
        // 1000 lines × 50 bytes = 50 KB: asked for whole, it is given whole.
        let line = "x".repeat(49);
        let content: String = (0..1000).map(|_| format!("{}\n", line)).collect();
        let path = tmp_file(&content);
        let out = ReadFileTool::default()
            .execute(&call(json!({"path": path, "limit": 1000})))
            .await;
        assert!(!out.is_error);
        assert_eq!(
            out.content.lines().filter(|l| l.starts_with('L')).count(),
            1000
        );
        assert!(!out.content.contains("offset="), "{}", out.content);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn a_line_longer_than_a_page_is_shown_whole_and_the_next_page_follows() {
        // A page is never empty and never cuts a line: the page is its one
        // long line, and the notice names the next line to read.
        let long = "y".repeat(100_000);
        let path = tmp_file(&format!("{long}\nsecond\n"));
        let out = ReadFileTool::default()
            .execute(&call(json!({"path": path})))
            .await;
        assert!(!out.is_error);
        assert!(out.content.contains(&long), "the line is whole");
        assert!(
            out.content.contains("use offset=2 to continue"),
            "{}",
            &out.content[100_000..]
        );
        let _ = std::fs::remove_file(&path);
    }

    // ── Binary detection ──────────────────────────────────────────────────────

    #[test]
    fn binary_extension_detected() {
        assert!(is_binary_extension("elf"));
        assert!(is_binary_extension("ELF")); // case-insensitive
        assert!(is_binary_extension("o"));
        assert!(is_binary_extension("bin"));
        assert!(is_binary_extension("zip"));
        assert!(!is_binary_extension("c"));
        assert!(!is_binary_extension("rs"));
        assert!(!is_binary_extension("txt"));
        assert!(!is_binary_extension("hex")); // Intel HEX is text
    }

    #[test]
    fn null_byte_triggers_binary_detection() {
        let data = b"hello\x00world";
        assert!(has_binary_content(data));
    }

    #[test]
    fn high_non_printable_fraction_triggers_binary_detection() {
        // >30% non-printable: mix in control bytes
        let mut data = vec![0x01u8; 40]; // 40 non-printable
        data.extend_from_slice(b"a".repeat(60).as_ref()); // 60 printable → 40% non-printable
        assert!(has_binary_content(&data));
    }

    #[test]
    fn normal_text_not_detected_as_binary() {
        let data = b"Hello, world!\nThis is a text file.\n";
        assert!(!has_binary_content(data));
    }

    #[test]
    fn empty_file_not_binary() {
        assert!(!has_binary_content(b""));
    }

    // ── Intel HEX generation ──────────────────────────────────────────────────

    #[test]
    fn ihex_always_ends_with_eof_record() {
        let lines = to_ihex_lines(b"hello");
        assert_eq!(lines.last().unwrap(), ":00000001FF");
    }

    #[test]
    fn ihex_eof_only_for_empty_input() {
        let lines = to_ihex_lines(b"");
        // ELA for seg 0 + EOF
        assert!(lines.last().unwrap() == ":00000001FF");
    }

    #[test]
    fn ihex_data_record_format_and_checksum() {
        // Single byte 0xFF at address 0x0000: :01000000FF00
        // checksum = ~(0x01 + 0x00 + 0x00 + 0x00 + 0xFF) + 1
        //          = ~(0x100) + 1 = ~0x00 + 1 = 0xFF + 1 = 0x00
        // :01000000FF00
        let lines = to_ihex_lines(&[0xFF]);
        // First line should be ELA for segment 0
        let ela = &lines[0];
        assert!(ela.starts_with(":02000004"), "expected ELA: {ela}");
        // Second line is the data record
        let data_rec = &lines[1];
        assert!(
            data_rec.starts_with(":01000000FF"),
            "unexpected record: {data_rec}"
        );
    }

    #[test]
    fn ihex_full_16_byte_line() {
        let data = [0u8; 16];
        let lines = to_ihex_lines(&data);
        // ELA + one 16-byte data record + EOF = 3 lines
        assert_eq!(lines.len(), 3, "expected 3 lines for 16 bytes: {:?}", lines);
        let rec = &lines[1];
        assert!(
            rec.starts_with(":10000000"),
            "expected 16-byte record: {rec}"
        );
    }

    #[test]
    fn ihex_ela_emitted_at_64k_boundary() {
        // 64 KB + 1 byte → should emit a second ELA record for segment 1
        let data = vec![0xAAu8; 65537];
        let lines = to_ihex_lines(&data);
        let ela_count = lines.iter().filter(|l| l.contains("000004")).count();
        assert!(
            ela_count >= 2,
            "expected at least 2 ELA records: {ela_count}"
        );
    }

    #[tokio::test]
    async fn binary_file_returns_ihex_output() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CTR: AtomicU32 = AtomicU32::new(0);
        let n = CTR.fetch_add(1, Ordering::Relaxed);
        let path = scratch_path(&format!("sven_binary_test_{}_{n}.bin", std::process::id()));
        std::fs::write(&path, b"\x7fELF\x00\x01\x02\x03").unwrap();

        let t = ReadFileTool::default();
        let out = t.execute(&call(json!({"path": path}))).await;
        assert!(!out.is_error, "binary should succeed: {}", out.content);
        assert!(
            out.content.contains("Intel HEX"),
            "should mention Intel HEX: {}",
            out.content
        );
        assert!(
            out.content.contains(":"),
            "should contain HEX records: {}",
            out.content
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn binary_file_pagination_works() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CTR: AtomicU32 = AtomicU32::new(0);
        let n = CTR.fetch_add(1, Ordering::Relaxed);
        let path = scratch_path(&format!("sven_binary_page_{}_{n}.bin", std::process::id()));
        // 64 bytes = 4 full 16-byte records + ELA + EOF = 6 lines
        std::fs::write(&path, vec![0xBBu8; 64]).unwrap();

        let t = ReadFileTool::default();
        // Limit to 2 lines (excluding the header note line)
        let out = t.execute(&call(json!({"path": path, "limit": 2}))).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains("offset="),
            "should suggest next offset: {}",
            out.content
        );
        let _ = std::fs::remove_file(&path);
    }

    // ── ascend_to_find tests ──────────────────────────────────────────────────

    #[test]
    fn ascent_works_in_a_workspace_that_is_deep_in_the_file_system() {
        use std::fs;
        // 20 components below the temporary directory, whatever that is.
        let mut deep =
            std::env::temp_dir().join(format!("sven_deep_ascend_{}", std::process::id()));
        for n in 0..20 {
            deep = deep.join(format!("d{n}"));
        }
        let real_dir = deep.join("subdir");
        fs::create_dir_all(&real_dir).unwrap();
        fs::write(real_dir.join("file.txt"), "hello").unwrap();
        let wrong = deep.join("project").join("subdir").join("file.txt");
        let found = ascend_to_find(&wrong.to_string_lossy());
        assert_eq!(found.as_deref(), Some(real_dir.join("file.txt").as_path()));
        let root = deep.ancestors().nth(20).unwrap().to_path_buf();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ascend_finds_file_one_level_up() {
        use std::fs;
        // Create structure: <tmp>/sven_ascend_test/workspace/project/subdir/file.txt
        // but the file actually lives at <tmp>/sven_ascend_test/workspace/subdir/file.txt
        let base = std::env::temp_dir().join(format!("sven_ascend_test_{}", std::process::id()));
        let workspace = base.join("workspace");
        let project = workspace.join("project");
        let workspace_subdir = workspace.join("subdir");
        let _ = fs::create_dir_all(&project);
        let _ = fs::create_dir_all(&workspace_subdir);
        let real_file = workspace_subdir.join("file.txt");
        fs::write(&real_file, "hello").unwrap();

        // The path the agent would construct (wrong: includes "project")
        let wrong_path = project.join("subdir").join("file.txt");
        assert!(!wrong_path.exists(), "wrong path should not exist");

        let found = ascend_to_find(&wrong_path.to_string_lossy());
        assert_eq!(
            found.as_deref(),
            Some(real_file.as_path()),
            "should find file one level up"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ascend_returns_none_for_truly_missing_file() {
        // Must be ABSOLUTE: `ascend_to_find` returns None for any relative path
        // (the next test pins that), so a relative path here would pass for the
        // wrong reason. Rooted in the environment's temp dir, never created.
        let missing = scratch_path("sven_no_such_dir_xyz/no_such_file.txt");
        let found = ascend_to_find(&missing);
        assert!(found.is_none());
    }

    #[test]
    fn ascend_returns_none_for_relative_path() {
        let found = ascend_to_find("relative/path/file.txt");
        assert!(found.is_none());
    }

    #[tokio::test]
    async fn read_file_resolves_via_ascend_and_reports_note() {
        use std::fs;
        let base = std::env::temp_dir().join(format!("sven_ascend_read_{}", std::process::id()));
        let workspace = base.join("ws");
        let project = workspace.join("proj");
        let real_dir = workspace.join("knowledge");
        let _ = fs::create_dir_all(&project);
        let _ = fs::create_dir_all(&real_dir);
        let real_file = real_dir.join("spec.md");
        fs::write(&real_file, "content line").unwrap();

        // Path the agent would try (includes "proj" which is wrong)
        let wrong_path = project.join("knowledge").join("spec.md");

        let t = ReadFileTool::default();
        let out = t
            .execute(&call(json!({"path": wrong_path.to_str().unwrap()})))
            .await;
        assert!(!out.is_error, "should succeed via ascend: {}", out.content);
        assert!(
            out.content.contains("content line"),
            "file content should be present"
        );
        assert!(
            out.content.contains("note: resolved to"),
            "should report resolution note"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
