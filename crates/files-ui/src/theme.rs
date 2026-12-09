// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Three-Layer BANYUX Executive Cobalt & Graphite Slate Design System for GTK4.
// Layer 1: Primitive palette definitions (@define-color bx_*)
// Layer 2: Semantic surface, text, border, and accent aliases
// Layer 3: Component rules for BANYUX File Manager chrome, tabs, split panes, and panels

use files_core::config::ThemePreference;
use gtk4::gdk::Display;
use gtk4::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION};
use std::cell::RefCell;

const DARK_TOKENS_CSS: &str = r#"
/* Layer 1: Primitives */
@define-color bx_slate_950 #12161f;
@define-color bx_slate_925 #161b25;
@define-color bx_slate_900 #1b212e;
@define-color bx_slate_850 #202736;
@define-color bx_slate_800 #273042;
@define-color bx_slate_750 #2e384d;
@define-color bx_slate_700 #37435c;
@define-color bx_slate_400 #94a3b8;
@define-color bx_slate_200 #cbd5e1;
@define-color bx_slate_50  #f1f5f9;

@define-color bx_blue_700  #1d4ed8;
@define-color bx_blue_600  #2563eb;
@define-color bx_blue_500  #3b82f6;
@define-color bx_blue_400  #60a5fa;
@define-color bx_amber_500 #f59e0b;
@define-color bx_red_500   #ef4444;
@define-color bx_green_500 #10b981;

/* Layer 2: Semantic */
@define-color bg_canvas      @bx_slate_925;
@define-color bg_chrome      @bx_slate_950;
@define-color bg_toolbar     @bx_slate_900;
@define-color bg_surface     @bx_slate_850;
@define-color bg_elevated    @bx_slate_800;
@define-color border_subtle  @bx_slate_750;
@define-color border_strong  @bx_slate_700;
@define-color fg_primary     @bx_slate_50;
@define-color fg_secondary   @bx_slate_200;
@define-color fg_muted       @bx_slate_400;
@define-color accent_primary @bx_blue_600;
@define-color accent_hover   @bx_blue_700;
@define-color accent_border  @bx_blue_500;
@define-color accent_text    @bx_blue_400;
@define-color accent_soft    alpha(@bx_blue_600, 0.20);
@define-color danger_color   @bx_red_500;
"#;

const LIGHT_TOKENS_CSS: &str = r#"
/* Layer 1 & 2: Executive Light Mode */
@define-color bg_canvas      #f8fafc;
@define-color bg_chrome      #eef2f7;
@define-color bg_toolbar     #f3f6fb;
@define-color bg_surface     #ffffff;
@define-color bg_elevated    #e9eff8;
@define-color border_subtle  #dbe3ef;
@define-color border_strong  #cbd5e1;
@define-color fg_primary     #0f172a;
@define-color fg_secondary   #1e293b;
@define-color fg_muted       #475569;
@define-color accent_primary #2563eb;
@define-color accent_hover   #1d4ed8;
@define-color accent_border  #2563eb;
@define-color accent_text    #1d4ed8;
@define-color accent_soft    alpha(#2563eb, 0.12);
@define-color danger_color   #dc2626;
"#;

const COMPONENT_RULES_CSS: &str = r#"
/* Layer 3: Component Styling */
window.bx-files-window {
  background-color: @bg_canvas;
  color: @fg_primary;
}

headerbar.bx-headerbar {
  background-image: none;
  background-color: @bg_chrome;
  color: @fg_primary;
  border-bottom: 1px solid @border_subtle;
  min-height: 40px;
  padding: 2px 8px;
}

.bx-brand-badge {
  background-color: @accent_soft;
  color: @accent_text;
  border: 1px solid alpha(@accent_border, 0.38);
  border-radius: 6px;
  padding: 2px 8px;
  font-weight: 700;
  font-size: 11.5px;
  letter-spacing: 0.4px;
}

.bx-tab-strip {
  background-color: @bg_chrome;
  border-bottom: 1px solid @border_subtle;
  padding: 4px 8px;
}

.bx-tab-item {
  background-color: transparent;
  color: @fg_muted;
  border: 1px solid transparent;
  border-radius: 7px;
  padding: 2px 6px;
}

.bx-tab-item:hover {
  background-color: alpha(@bg_elevated, 0.55);
  color: @fg_primary;
}

.bx-tab-item.active-tab {
  background-color: @bg_elevated;
  color: @fg_primary;
  border-color: @border_strong;
  border-top: 2px solid @accent_border;
}

.bx-tab-btn {
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 3px 6px;
  min-height: 24px;
  color: inherit;
  font-weight: 600;
  font-size: 12.5px;
}

.bx-toolbar {
  background-color: @bg_toolbar;
  border-bottom: 1px solid @border_subtle;
  padding: 5px 10px;
}

.bx-location-capsule {
  background-color: @bg_chrome;
  border: 1px solid @border_strong;
  border-radius: 8px;
  padding: 2px 6px;
}

.bx-location-capsule:focus-within {
  border-color: @accent_border;
}

button.bx-crumb {
  background-image: none;
  background-color: transparent;
  border: 1px solid transparent;
  border-radius: 5px;
  padding: 2px 8px;
  min-height: 24px;
  color: @fg_secondary;
  font-size: 12.5px;
  font-weight: 500;
}

button.bx-crumb:hover {
  background-color: @bg_elevated;
  border-color: @border_subtle;
  color: @fg_primary;
}

button.bx-crumb.current-crumb {
  background-color: @accent_soft;
  border-color: alpha(@accent_border, 0.35);
  color: @accent_text;
  font-weight: 600;
}

button.bx-primary-btn {
  background-image: none;
  background-color: @accent_primary;
  color: #ffffff;
  border: 1px solid @accent_primary;
  border-radius: 7px;
  padding: 4px 12px;
  font-weight: 600;
}

button.bx-primary-btn:hover {
  background-color: @accent_hover;
  border-color: @accent_hover;
}

button.bx-danger-btn {
  background-image: none;
  background-color: transparent;
  color: @danger_color;
  border: 1px solid alpha(@danger_color, 0.48);
  border-radius: 7px;
  padding: 4px 10px;
  font-weight: 600;
}

button.bx-danger-btn:hover {
  background-color: alpha(@danger_color, 0.14);
  border-color: @danger_color;
}

.bx-sidebar {
  background-color: @bg_toolbar;
  border-right: 1px solid @border_subtle;
  padding: 8px 6px;
}

.bx-section-title {
  color: @fg_muted;
  font-size: 10.5px;
  font-weight: 700;
  letter-spacing: 0.7px;
  padding: 6px 8px 3px 8px;
}

button.bx-place-row {
  background-image: none;
  background-color: transparent;
  border: 1px solid transparent;
  border-radius: 7px;
  padding: 5px 9px;
  min-height: 28px;
  color: @fg_secondary;
  font-weight: 500;
}

button.bx-place-row:hover {
  background-color: @bg_elevated;
  color: @fg_primary;
}

button.bx-place-row.active-place {
  background-color: @accent_soft;
  border-color: alpha(@accent_border, 0.35);
  color: @accent_text;
  font-weight: 600;
}

.bx-pane-frame {
  background-color: @bg_surface;
  border: 1px solid @border_subtle;
  border-radius: 8px;
  margin: 4px;
}

.bx-pane-frame.active-pane {
  border-color: @accent_border;
}

.bx-pane-header {
  background-color: @bg_toolbar;
  border-bottom: 1px solid @border_subtle;
  padding: 4px 10px;
  font-size: 12px;
}

.bx-search-bar {
  background-color: @bg_toolbar;
  border-bottom: 1px solid @border_subtle;
  padding: 6px 10px;
}

.bx-trash-banner {
  background-color: alpha(@accent_primary, 0.12);
  border-bottom: 1px solid alpha(@accent_border, 0.32);
  padding: 6px 12px;
}

.bx-info-panel {
  background-color: @bg_toolbar;
  border-left: 1px solid @border_subtle;
  padding: 12px;
}

.bx-preview-box {
  background-color: @bg_chrome;
  border: 1px solid @border_subtle;
  border-radius: 8px;
  padding: 8px;
}

.bx-statusbar {
  background-color: @bg_chrome;
  border-top: 1px solid @border_subtle;
  padding: 4px 12px;
  font-size: 12px;
  color: @fg_muted;
}

.bx-icon-card {
  padding: 6px;
  border-radius: 7px;
}

.bx-compact-card {
  padding: 3px 8px;
  border-radius: 6px;
}

.bx-muted {
  color: @fg_muted;
}

.bx-transfer-card {
  background-color: @bg_surface;
  border: 1px solid @border_subtle;
  border-radius: 8px;
  padding: 8px 10px;
}

/* Native GTK4 virtualized view surfaces & executive controls */
columnview,
columnview > listview,
gridview,
listview,
textview,
textview > text {
  background-color: @bg_surface;
  color: @fg_primary;
}

columnview > header > button {
  background-image: none;
  background-color: @bg_toolbar;
  color: @fg_muted;
  border: none;
  border-bottom: 1px solid @border_subtle;
  border-right: 1px solid alpha(@border_subtle, 0.55);
  border-radius: 0;
  padding: 5px 8px;
  font-size: 11.5px;
  font-weight: 700;
}

columnview > listview > row:hover,
gridview > child:hover {
  background-color: alpha(@bg_elevated, 0.72);
}

columnview > listview > row:selected,
gridview > child:selected {
  background-color: alpha(@accent_primary, 0.28);
  color: @fg_primary;
  outline: 1px solid alpha(@accent_border, 0.55);
}

.bx-headerbar button,
.bx-toolbar button,
.bx-tab-strip > button,
.bx-statusbar button,
.bx-pane-header button,
dropdown > button {
  background-image: none;
  background-color: @bg_elevated;
  color: @fg_secondary;
  border: 1px solid @border_subtle;
  border-radius: 7px;
}

.bx-headerbar button:hover,
.bx-toolbar button:hover,
.bx-tab-strip > button:hover,
.bx-statusbar button:hover,
.bx-pane-header button:hover,
dropdown > button:hover {
  background-color: @border_subtle;
  border-color: @border_strong;
  color: @fg_primary;
}

.bx-location-capsule button.bx-crumb {
  background-color: transparent;
  border-color: transparent;
}

.bx-location-capsule button.bx-crumb.current-crumb {
  background-color: @accent_soft;
  border-color: alpha(@accent_border, 0.38);
  color: @accent_text;
}

entry {
  background-color: @bg_chrome;
  color: @fg_primary;
  border: 1px solid @border_strong;
  border-radius: 7px;
}
"#;

thread_local! {
    static ACTIVE_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

pub fn build_stylesheet(pref: ThemePreference) -> String {
    let use_light = match pref {
        ThemePreference::Light => true,
        ThemePreference::Dark => false,
        ThemePreference::System => gtk4::Settings::default()
            .map(|s| !s.is_gtk_application_prefer_dark_theme())
            .unwrap_or(false),
    };
    let tokens = if use_light {
        LIGHT_TOKENS_CSS
    } else {
        DARK_TOKENS_CSS
    };
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(!use_light);
    }
    format!("{tokens}\n{COMPONENT_RULES_CSS}")
}

pub fn apply_theme(pref: ThemePreference) {
    let Some(display) = Display::default() else {
        return;
    };
    let css = build_stylesheet(pref);
    let provider = CssProvider::new();
    provider.load_from_data(&css);

    ACTIVE_PROVIDER.with(|slot| {
        if let Some(prev) = slot.borrow_mut().take() {
            gtk4::style_context_remove_provider_for_display(&display, &prev);
        }
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        *slot.borrow_mut() = Some(provider);
    });
}
