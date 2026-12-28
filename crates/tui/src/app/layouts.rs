// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Named layouts in the application (SL-SPEC-012 section 13.1): the
//! choices from the built-ins and the configuration, applying one to the
//! shown tab, the next one, and the tab's tree as configuration to save.

use sven_frontend::Layout;

use crate::app::App;
use crate::ui::toast::Toast;

impl App {
    /// Every layout the person can choose, built-in then configured
    /// (LAY-6); a refused configured layout is not one (LAY-3).
    pub(crate) fn layout_choices(&self) -> Vec<(String, Layout)> {
        crate::windows::layout::choices(&self.tui_config.windows.layouts, &self.views).0
    }

    /// Says, once each, which configured layouts were refused and why
    /// (LAY-3); sven goes on without them.
    pub(crate) fn say_refused_layouts(&mut self) {
        let (_, refused) =
            crate::windows::layout::choices(&self.tui_config.windows.layouts, &self.views);
        for message in refused {
            self.ui
                .push_toast(Toast::info(format!("{message}; it is not used")));
        }
    }

    /// Arranges the shown tab as the layout `name` (LAY-5); false when
    /// there is no such layout.
    pub(crate) async fn apply_layout(&mut self, name: &str) -> bool {
        let Some((_, layout)) = self.layout_choices().into_iter().find(|(n, _)| n == name) else {
            return false;
        };
        self.arrange_tab(&layout).await;
        self.last_layout = Some(name.to_string());
        true
    }

    /// Arranges the shown tab as `layout` (LAY-5) and asks each view it
    /// made what it loads.
    pub(crate) async fn arrange_tab(&mut self, layout: &Layout) {
        let before = self.tab.order();
        let views = &self.views;
        // A chat pane that closes stops nothing (WIN-7): its conversation
        // goes on and is in the library.
        drop(self.tab.apply(layout, &mut |view| views.make(view)));
        self.ui.selection = None;
        self.ui.resizing = false;
        for id in self.tab.order() {
            if !before.contains(&id) {
                let effects = self.with_pane(id, |v, cx| v.opened(cx)).unwrap_or_default();
                Box::pin(self.apply_effects(id, effects)).await;
            }
        }
    }

    /// Applies the layout after the one applied last, around the end
    /// (`C-w Space`, LAY-6).
    pub(crate) async fn next_layout(&mut self) {
        let choices = self.layout_choices();
        let at = self
            .last_layout
            .as_ref()
            .and_then(|last| choices.iter().position(|(n, _)| n == last))
            .map_or(1, |i| (i + 1) % choices.len());
        if let Some((name, _)) = choices.get(at) {
            let name = name.clone();
            self.apply_layout(&name).await;
        }
    }

    /// "Save layout as" (LAY-7): asks for a name, proposing the first
    /// `layout-N` that is not a layout yet.
    pub(crate) fn save_layout(&mut self) {
        let taken: Vec<String> = self.layout_choices().into_iter().map(|(n, _)| n).collect();
        let proposed = (1..)
            .map(|n| format!("layout-{n}"))
            .find(|n| !taken.contains(n))
            .unwrap_or_default();
        self.ui.prompt = Some(crate::app::prompt::Prompt {
            label: "Save the tab's layout as".into(),
            text: proposed,
            purpose: crate::app::prompt::Prompted::LayoutName,
        });
    }

    /// The name written for the layout: a name of a layout already is
    /// confirmed before it is replaced.
    pub(crate) fn layout_named(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        if self.layout_choices().iter().any(|(n, _)| n == name) {
            self.ui.prompt = Some(crate::app::prompt::Prompt {
                label: format!("replace the layout {name}? y or n"),
                text: String::new(),
                purpose: crate::app::prompt::Prompted::ReplaceLayout(name.to_string()),
            });
            return;
        }
        self.write_layout(name);
    }

    /// Writes the shown tab's tree as `tui.windows.layouts.<name>` of the
    /// user configuration file, by a worker (RSP-1): the file is read, the
    /// key set, the result checked as sven reads it, and the file written
    /// whole and atomically as block YAML (D-33). The layout is a choice at
    /// once; a toast says where it was written, or why not.
    pub(crate) fn write_layout(&mut self, name: &str) {
        let layout = self.tab.layout();
        self.tui_config
            .windows
            .layouts
            .insert(name.to_string(), layout.clone());
        let name = name.to_string();
        let task = tokio::task::spawn_blocking(move || write_layout_file(&name, &layout));
        let toasts = self.toast_tx.clone();
        self.layout_write = Some(tokio::spawn(async move {
            let said = match task.await {
                Ok(Ok(file)) => Ok(format!("Saved the layout in {}", file.display())),
                Ok(Err(e)) => Err(format!("the layout was not saved: {e}")),
                Err(e) => Err(format!("the layout was not saved: {e}")),
            };
            if let Some(toasts) = toasts {
                let _ = toasts.send(toast_of(&said)).await;
            }
            said
        }));
    }

    /// Waits for the layout's write and shows its toast (the tests).
    #[cfg(test)]
    pub(crate) async fn settle_layout_write(&mut self) {
        if let Some(task) = self.layout_write.take() {
            if let Ok(said) = task.await {
                self.ui.push_toast(toast_of(&said));
            }
        }
    }
}

/// The toast for what a layout's write said.
fn toast_of(said: &Result<String, String>) -> Toast {
    match said {
        Ok(words) => Toast::success(words.clone()),
        Err(words) => Toast::info(words.clone()),
    }
}

/// Sets `tui.windows.layouts.<name>` to `layout` in the user configuration
/// file and writes it, after the result is checked as sven reads it.
fn write_layout_file(name: &str, layout: &Layout) -> Result<std::path::PathBuf, String> {
    use sven_config::{scope, ConfigDocument};
    let file = scope::user_file().ok_or("there is no user configuration directory")?;
    let value = serde_yaml::to_value(layout).map_err(|e| e.to_string())?;
    let path = ["tui", "windows", "layouts", name].map(str::to_string);
    let read = scope::read_file(&file).map_err(|e| e.to_string())?;
    let document = scope::with_value_at(read, &path, value)?;
    sven_frontend::Settings::validate(&ConfigDocument::from_value(document.clone()))
        .map_err(|e| format!("{e}; {} is unchanged", file.display()))?;
    scope::write_file(&file, &document).map_err(|e| e.to_string())?;
    Ok(file)
}
