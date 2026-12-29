// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The configuration file as the `sven` program reads it: the sections a
//! session runs under ([`Config`]) and the interactive UI's own `tui:`
//! section ([`TuiConfig`]).
//!
//! The runtime sections are owned by the crates that read them and put
//! together by [`sven_bootstrap::Config`]; the `tui:` section is owned here,
//! because this is the crate the interactive UI is wired through. [`Settings`]
//! is the whole file - what [`Settings::load`] reads, reports unknown keys
//! against, and settles. A program that has no UI (an embedded agent, the
//! MCP server) reads only [`Config::load`].
//!
//! Swedish Embedded AB implements configuration for agent frontends for its
//! clients. If your team needs expertise in layered, validated configuration
//! for language-model agents then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sven_bootstrap::Config;
use sven_config::{ConfigDocument, Schema};

/// The `tui:` section of the configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TuiConfig {
    /// Colour theme: "dark" | "light" | "solarized"
    pub theme: String,
    /// Show line numbers in code blocks
    pub code_line_numbers: bool,
    /// Width used for markdown wrapping (0 = auto)
    pub wrap_width: u16,
    /// Use plain ASCII borders/indicators instead of Unicode box-drawing and
    /// Braille characters.  Enable this when the terminal font lacks wide
    /// Unicode support (the font renders replacement glyphs / "gibberish").
    /// Can also be forced with the SVEN_ASCII_BORDERS=1 environment variable.
    #[serde(default)]
    pub ascii_borders: bool,
    /// Show the model's thinking in the chat. Off by default: the thinking
    /// is kept in the session, and the status bar says "Thinking" while it
    /// streams.
    pub show_thinking: bool,
    /// Voice dictation (Ctrl+G).
    pub voice: VoiceConfig,
    /// The key map: its profile and single overrides.
    pub keys: KeysConfig,
    /// Share each interactive session with the server you signed in to
    /// (`sven auth login`) from its first entry, as `--share` does for one
    /// run. Off by default: sessions stay on this machine until you share
    /// one (`/share`, `sven share`). No account or server setting changes
    /// this. Model calls go where you chose either way.
    pub record: bool,
    /// Labels every recorded interactive session is given, besides those of
    /// `--label`.
    pub labels: Vec<String>,
    /// How the terminal arranges its views in panes and tabs.
    pub windows: WindowsConfig,
    /// How the chat draws what it shows.
    pub chat: ChatConfig,
    /// How a copy reaches the clipboard.
    pub clipboard: ClipboardConfig,
    /// How the terminal shows the conversation's loop.
    pub loops: LoopsConfig,
}

/// The `tui.loops:` section.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LoopsConfig {
    /// Whether the work view opens by itself, one time, when a loop becomes
    /// ready in the conversation (`auto`, the default) or never (`never`).
    pub open: LoopsOpen,
}

/// When the work view opens by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoopsOpen {
    /// Once for a conversation, beside the chat, as the windows settings say.
    #[default]
    Auto,
    /// Only when the person opens it.
    Never,
}

/// The `tui.clipboard:` section.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ClipboardConfig {
    /// The most bytes of text a copy sends to the terminal's clipboard
    /// (OSC 52); a larger copy is not sent, and sven says so.
    pub osc52_max: usize,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { osc52_max: 100_000 }
    }
}

/// The `tui.chat:` section.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ChatConfig {
    /// The rows of the box an expanded tool result longer than this is
    /// drawn in, with a scrollbar and its count of lines.
    pub result_lines: u16,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self { result_lines: 12 }
    }
}

/// The `tui.windows:` section.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WindowsConfig {
    /// Where a view opens: `beside` (the default: in a pane beside the pane
    /// in focus) or `tab` (in a tab of its own, one screen at a time).
    pub open: WindowOpen,
    /// The other panes of a tab show what the person selects in one (the
    /// default); `false` keeps each where it is.
    pub follow: bool,
    /// The arrangement at start: `last` (the default: as the terminal was
    /// left in this project) or the name of a layout.
    pub start: String,
    /// Named layouts, each a tree of `row`, `col` and `view` nodes with
    /// optional `share`s; one named as a built-in (`chat`, `work`,
    /// `review`, `oversee`) replaces it.
    pub layouts: std::collections::BTreeMap<String, Layout>,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            open: WindowOpen::default(),
            follow: true,
            start: "last".into(),
            layouts: std::collections::BTreeMap::new(),
        }
    }
}

/// An arrangement of views as data: views side by side (`row`), stacked
/// (`col`), or one view by its registered name, each with its share of
/// its parent's length (default 1). It holds no conversation and no
/// content, so it can be shared and used in any folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Layout {
    /// Children side by side.
    Row {
        row: Vec<Layout>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        share: u16,
    },
    /// Children stacked.
    Col {
        col: Vec<Layout>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        share: u16,
    },
    /// One view.
    View {
        view: String,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        share: u16,
    },
}

fn one() -> u16 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_one(share: &u16) -> bool {
    *share == 1
}

impl Layout {
    /// Its share of its parent's length.
    #[must_use]
    pub fn share(&self) -> u16 {
        match self {
            Self::Row { share, .. } | Self::Col { share, .. } | Self::View { share, .. } => *share,
        }
    }
}

/// Where a view opens (`tui.windows.open`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WindowOpen {
    /// In a pane beside the pane in focus.
    #[default]
    Beside,
    /// In a tab of its own; closing the view returns to the tab before.
    Tab,
}

/// The `tui.keys:` section: which bindings the terminal uses
/// (`docs/reference/keys.md`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct KeysConfig {
    /// `vim` (the default: normal mode in the panes, insert mode in the
    /// input box) or `cua` (the common desktop keys).
    pub profile: String,
    /// Single bindings by scope, then key sequence, to an action's name or
    /// `none`. sven refuses a result whose bindings conflict.
    pub bind: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            profile: "vim".into(),
            bind: std::collections::BTreeMap::new(),
        }
    }
}

/// The `tui.voice:` section: where speech is transcribed and how.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct VoiceConfig {
    /// The provider that transcribes: `sven` (the default; the signed-in
    /// service) or the name of a `providers:` entry, a local brain among them.
    pub provider: Option<String>,
    /// The speech-to-text model asked for.
    pub model: String,
    /// ISO-639-1 language hint (`sv`, `en`); unset lets the model detect it.
    pub language: Option<String>,
    /// Show provisional text while speaking (about one request per second of
    /// speech, each billed). Off sends one request per phrase.
    pub live_preview: bool,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: sven_voice::DEFAULT_MODEL.into(),
            language: None,
            live_preview: true,
        }
    }
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            code_line_numbers: false,
            wrap_width: 0,
            ascii_borders: false,
            show_thinking: false,
            voice: VoiceConfig::default(),
            keys: KeysConfig::default(),
            record: false,
            labels: Vec::new(),
            windows: WindowsConfig::default(),
            chat: ChatConfig::default(),
            clipboard: ClipboardConfig::default(),
            loops: LoopsConfig::default(),
        }
    }
}

/// Every section of the configuration file: what a session runs under, and
/// how the interactive UI looks.
///
/// Serializes in the layout of the file: the runtime sections and `tui:` side
/// by side.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct Settings {
    /// The sections a session is built from.
    #[serde(flatten)]
    pub runtime: Config,
    /// The interactive UI.
    pub tui: TuiConfig,
}

/// The one section of the file that is the UI's, as the document is read.
#[derive(Deserialize, Default)]
#[serde(default)]
struct TuiSection {
    tui: TuiConfig,
}

impl Settings {
    /// Loads the configuration file the way [`Config::load`] does, with the
    /// `tui:` section read as well.
    ///
    /// # Errors
    ///
    /// As [`ConfigDocument::load`].
    pub fn load(extra: Option<&Path>) -> anyhow::Result<Self> {
        let document = ConfigDocument::load(extra)?;
        document.warn_unknown_keys(&Schema::of::<Self>());
        Ok(Self::from_document(&document))
    }

    /// [`Self::load`] from the `extra` file alone ([`ConfigDocument::load_explicit`]).
    ///
    /// # Errors
    ///
    /// As [`ConfigDocument::load_explicit`].
    pub fn load_explicit(extra: Option<&Path>) -> anyhow::Result<Self> {
        let document = ConfigDocument::load_explicit(extra)?;
        document.warn_unknown_keys(&Schema::of::<Self>());
        Ok(Self::from_document(&document))
    }

    /// Whether `document` is a configuration sven reads as written: every
    /// key one it knows, every value of its type. What a command that writes
    /// the file checks before it saves, so a mistake is refused rather than
    /// found as a warning on the next start.
    ///
    /// # Errors
    ///
    /// Each key sven does not know, else why a value cannot be read.
    pub fn validate(document: &ConfigDocument) -> Result<(), String> {
        let unknown = document.unknown_keys(&Schema::of::<Self>());
        if !unknown.is_empty() {
            return Err(unknown.join("; "));
        }
        document.check::<Config>()?;
        document.check::<TuiSection>()
    }

    /// The settings `document` holds, settled ([`Config::settle_from`]).
    ///
    /// A document that cannot be read as settings is ignored whole, runtime
    /// sections and `tui:` alike (see [`ConfigDocument::decode`]).
    #[must_use]
    pub fn from_document(document: &ConfigDocument) -> Self {
        let (mut runtime, TuiSection { tui }): (Config, TuiSection) = document.decode_pair();
        runtime.settle_from(document);
        Self { runtime, tui }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tui_section_is_read_beside_the_runtime_sections() {
        let document = ConfigDocument::from_yaml(
            "agent: {max_tool_rounds: 5}\ntui: {wrap_width: 100, ascii_borders: true}\n",
        )
        .unwrap();
        let settings = Settings::from_document(&document);
        assert_eq!(settings.runtime.agent.max_tool_rounds, 5);
        assert_eq!(settings.tui.wrap_width, 100);
        assert!(settings.tui.ascii_borders);
        assert_eq!(settings.tui.theme, "dark");
    }

    #[test]
    fn a_bad_tui_value_discards_the_whole_file_as_it_always_has() {
        let document =
            ConfigDocument::from_yaml("agent: {max_tool_rounds: 5}\ntui: {wrap_width: wide}\n")
                .unwrap();
        let settings = Settings::from_document(&document);
        assert_eq!(settings.runtime.agent.max_tool_rounds, 200);
    }

    #[test]
    fn the_tui_section_is_reported_against_its_own_keys() {
        let document = ConfigDocument::from_yaml("tui: {colour: red}\n").unwrap();
        assert_eq!(
            document.unknown_keys(&Schema::of::<Settings>()),
            ["Unrecognised config field `tui.colour` - check spelling or update sven"]
        );
        assert!(document
            .unknown_keys(&Schema::of::<Config>().allowing("tui"))
            .is_empty());
    }

    #[test]
    fn voice_dictation_defaults_and_is_a_known_section() {
        let voice = Settings::default().tui.voice;
        assert_eq!(voice.model, "qwen/qwen3-asr-0.6b");
        assert!(voice.live_preview);
        assert_eq!((voice.provider, voice.language), (None, None));

        let document = ConfigDocument::from_yaml(
            "tui: {voice: {provider: local, language: sv, live_preview: false, pitch: 1}}\n",
        )
        .unwrap();
        assert_eq!(
            document.unknown_keys(&Schema::of::<Settings>()),
            ["Unrecognised config field `tui.voice.pitch` - check spelling or update sven"]
        );
        let voice = Settings::from_document(&document).tui.voice;
        assert_eq!(voice.provider.as_deref(), Some("local"));
        assert_eq!(voice.language.as_deref(), Some("sv"));
        assert!(!voice.live_preview);
        assert_eq!(voice.model, "qwen/qwen3-asr-0.6b");
    }

    #[test]
    fn the_settings_serialize_in_the_layout_of_the_file() {
        let value = serde_json::to_value(Settings::default()).unwrap();
        for section in ["model", "agent", "tools", "providers", "mcp_servers", "tui"] {
            assert!(value.get(section).is_some(), "{section}");
        }
    }
}
