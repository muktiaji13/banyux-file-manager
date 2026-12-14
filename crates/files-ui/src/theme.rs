// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Three-Layer BANYUX Executive Cobalt & Graphite Slate Design System for GTK4.
// Optimized for Dolphin-grade visual comfort, low chrome clutter, full-color icons,
// spacious icon cards, and sidebar device capacity meters.

use files_core::config::ThemePreference;
use gtk4::gdk::Display;
use gtk4::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION};
use std::cell::RefCell;

const DARK_TOKENS_CSS: &str = r#"
/* Layer 1: Primitives */
@define-color bx_slate_950 #11151d;
@define-color bx_slate_925 #151a24;
@define-color bx_slate_900 #1a202c;
@define-color bx_slate_850 #1e2533;
@define-color bx_slate_800 #252e40;
@define-color bx_slate_750 #2c364b;
@define-color bx_slate_700 #36425b;
@define-color bx_slate_400 #94a3b8;
@define-color bx_slate_200 #cbd5e1;
@define-color bx_slate_50  #f1f5f9;

@define-color bx_blue_700  #1d4ed8;
@define-color bx_blue_600  #2563eb;
@define-color bx_blue_500  #3b82f6;
@define-color bx_blue_400  #60a5fa;
@define-color bx_amber_400 #fbbf24;
@define-color bx_red_500   #ef4444;

/* Layer 2: Semantic */
@define-color bg_canvas      @bx_slate_925;
@define-color bg_chrome      @bx_slate_950;
@define-color bg_toolbar     @bx_slate_900;
@define-color bg_surface     @bx_slate_925;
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
@define-color accent_soft    alpha(@bx_blue_600, 0.22);
@define-color star_active    @bx_amber_400;
@define-color danger_color   @bx_red_500;
"#;

const LIGHT_TOKENS_CSS: &str = r#"
/* Layer 1 & 2: Executive Light Mode */
@define-color bg_canvas      #ffffff;
@define-color bg_chrome      #eef2f7;
@define-color bg_toolbar     #f4f7fb;
@define-color bg_surface     #ffffff;
@define-color bg_elevated    #e7eef8;
@define-color border_subtle  #dce4f0;
@define-color border_strong  #cbd5e1;
@define-color fg_primary     #0f172a;
@define-color fg_secondary   #1e293b;
@define-color fg_muted       #64748b;
@define-color accent_primary #2563eb;
@define-color accent_hover   #1d4ed8;
@define-color accent_border  #2563eb;
@define-color accent_text    #1d4ed8;
@define-color accent_soft    alpha(#2563eb, 0.13);
@define-color star_active    #d97706;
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
  min-height: 36px;
  padding: 1px 8px;
}

.bx-brand-badge {
  background-color: @accent_soft;
  color: @accent_text;
  border: 1px solid alpha(@accent_border, 0.36);
  border-radius: 6px;
  padding: 2px 8px;
  font-weight: 700;
  font-size: 11px;
  letter-spacing: 0.4px;
}

.bx-toolbar {
  background-color: @bg_toolbar;
  border-bottom: 1px solid @border_subtle;
  padding: 5px 10px;
}

.bx-segmented {
  background-color: @bg_chrome;
  border: 1px solid @border_subtle;
  border-radius: 7px;
  padding: 1px;
}

button.bx-seg-btn {
  background-image: none;
  background-color: transparent;
  color: @fg_muted;
  border: none;
  border-radius: 5px;
  padding: 3px 9px;
  min-height: 24px;
  font-size: 12px;
  font-weight: 600;
}

button.bx-seg-btn:hover {
  color: @fg_primary;
  background-color: alpha(@bg_elevated, 0.55);
}

button.bx-seg-btn.active-seg {
  background-color: @accent_primary;
  color: #ffffff;
}

.bx-tab-strip {
  background-color: @bg_chrome;
  border-bottom: 1px solid @border_subtle;
  padding: 3px 8px;
}

.bx-tab-item {
  background-color: transparent;
  color: @fg_muted;
  border: 1px solid transparent;
  border-radius: 6px;
  padding: 1px 5px;
}

.bx-tab-item:hover {
  background-color: alpha(@bg_elevated, 0.55);
  color: @fg_primary;
}

.bx-tab-item.active-tab {
  background-color: @bg_surface;
  color: @fg_primary;
  border-color: @border_strong;
  border-top: 2px solid @accent_border;
}

.bx-tab-btn {
  background: transparent;
  border: none;
  box-shadow: none;
  padding: 2px 5px;
  min-height: 22px;
  color: inherit;
  font-weight: 600;
  font-size: 12px;
}

.bx-location-capsule {
  background-color: @bg_chrome;
  border: 1px solid @border_subtle;
  border-radius: 7px;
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
  padding: 2px 7px;
  min-height: 23px;
  color: @fg_secondary;
  font-size: 12.5px;
  font-weight: 500;
}

button.bx-crumb:hover {
  background-color: @bg_elevated;
  color: @fg_primary;
}

button.bx-crumb.current-crumb {
  background-color: @accent_soft;
  border-color: alpha(@accent_border, 0.35);
  color: @accent_text;
  font-weight: 700;
}

button.bx-primary-btn {
  background-image: none;
  background-color: @accent_primary;
  color: #ffffff;
  border: 1px solid @accent_primary;
  border-radius: 7px;
  padding: 4px 11px;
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
  padding: 4px 5px 8px 5px;
}

.bx-sidebar button.bx-tab-btn {
  min-width: 18px;
  min-height: 18px;
  padding: 1px 2px;
}

.bx-section-title {
  color: @fg_muted;
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.5px;
  padding: 5px 6px 1px 6px;
}

button.bx-place-row {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  border-radius: 5px;
  padding: 2px 6px;
  min-height: 22px;
  color: @fg_secondary;
  font-size: 12px;
  font-weight: 500;
}

button.bx-place-row:hover {
  background-color: alpha(@bg_elevated, 0.72);
  color: @fg_primary;
}

button.bx-place-row.active-place {
  background-color: @accent_soft;
  color: @accent_text;
  font-weight: 600;
}

.bx-device-card {
  padding: 1px 2px 3px 2px;
  border-radius: 5px;
}

progressbar.bx-device-meter trough {
  min-height: 3px;
  border-radius: 2px;
  background-color: alpha(@border_strong, 0.55);
}

progressbar.bx-device-meter progress {
  min-height: 3px;
  border-radius: 2px;
  background-color: @accent_border;
}

.bx-pane-frame {
  background-color: @bg_surface;
  border: 1px solid transparent;
}

.bx-pane-frame.split-mode {
  border-color: @border_subtle;
  border-radius: 6px;
  margin: 3px;
}

.bx-pane-frame.active-pane {
  border-color: @accent_border;
  border-radius: 6px;
  margin: 3px;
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
  background-color: alpha(@accent_primary, 0.13);
  border-bottom: 1px solid alpha(@accent_border, 0.32);
  padding: 6px 12px;
}

.bx-info-panel {
  background-color: @bg_toolbar;
  border-left: 1px solid @border_subtle;
  padding: 7px 8px;
  font-size: 11.5px;
}

.bx-preview-box {
  background-color: alpha(@bg_chrome, 0.48);
  border: 1px solid @border_subtle;
  border-radius: 8px;
  padding: 6px;
}

.bx-statusbar {
  background-color: @bg_chrome;
  border-top: 1px solid @border_subtle;
  padding: 4px 12px;
  font-size: 12px;
  color: @fg_muted;
}

.bx-icon-card {
  padding: 8px 6px;
  border-radius: 8px;
}

.bx-card-title {
  font-size: 12.5px;
  font-weight: 500;
  color: @fg_primary;
}

.bx-card-sub {
  font-size: 11px;
  color: @fg_muted;
}

.bx-compact-card {
  padding: 4px 8px;
  border-radius: 6px;
}

.bx-muted {
  color: @fg_muted;
}

button.bx-star-btn {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  padding: 1px 3px;
  min-height: 22px;
  min-width: 22px;
  font-size: 15px;
  color: @fg_muted;
}

button.bx-star-btn.star-on {
  color: @star_active;
}

.bx-transfer-card {
  background-color: @bg_elevated;
  border: 1px solid @border_subtle;
  border-radius: 8px;
  padding: 8px 10px;
}

/* Native GTK4 virtualized view surfaces */
columnview,
columnview > listview,
gridview,
listview,
textview,
textview > text {
  background-color: @bg_surface;
  color: @fg_primary;
}

gridview {
  padding: 10px 12px;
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
  background-color: alpha(@bg_elevated, 0.65);
  border-radius: 8px;
}

columnview > listview > row:selected,
gridview > child:selected {
  background-color: alpha(@accent_primary, 0.24);
  color: @fg_primary;
  border-radius: 8px;
  outline: 1px solid alpha(@accent_border, 0.65);
}

.bx-headerbar button,
.bx-toolbar > button,
.bx-tab-strip > button,
.bx-statusbar button,
.bx-pane-header button,
dropdown > button {
  background-image: none;
  background-color: @bg_elevated;
  color: @fg_secondary;
  border: 1px solid @border_subtle;
  border-radius: 7px;
  min-height: 26px;
}

.bx-headerbar button:hover,
.bx-toolbar > button:hover,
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
  min-height: 26px;
}

/* Cobalt Blue Scrollbars (vertical & horizontal) */
scrollbar {
  background-image: none;
  background-color: transparent;
  border: none;
}

scrollbar trough,
scrollbar > range > trough {
  background-image: none;
  background-color: alpha(@bg_chrome, 0.36);
  border-radius: 999px;
  border: none;
  margin: 2px;
}

scrollbar slider,
scrollbar > range > trough > slider {
  background-image: none;
  background-color: alpha(@accent_border, 0.78);
  border-radius: 999px;
  border: none;
  min-width: 7px;
  min-height: 30px;
  margin: 1px;
}

scrollbar.horizontal slider,
scrollbar.horizontal > range > trough > slider {
  min-width: 30px;
  min-height: 7px;
}

scrollbar slider:hover,
scrollbar > range > trough > slider:hover {
  background-color: @accent_border;
}

scrollbar slider:active,
scrollbar > range > trough > slider:active {
  background-color: @accent_primary;
}

/* Unified BANYUX Popover / Context Menu / Top-Left View Menu Styling */
popover,
popover.background {
  background-color: transparent;
  background-image: none;
  border: none;
  box-shadow: none;
  padding: 0;
  margin: 0;
}

popover > contents,
popover.background > contents {
  background-image: none;
  background-color: @bg_toolbar;
  color: @fg_primary;
  border: 1px solid @border_strong;
  border-radius: 2px;
  padding: 6px;
  margin: 0;
  box-shadow: none;
}

popover > arrow,
popover.background > arrow {
  background-image: none;
  background-color: @bg_toolbar;
  border: 1px solid @border_strong;
  box-shadow: none;
}

popover separator {
  background-color: @border_subtle;
  min-height: 1px;
  margin: 4px 2px;
}

popover button {
  background-image: none;
  background-color: transparent;
  color: @fg_primary;
  border: 1px solid transparent;
  border-radius: 7px;
  padding: 5px 10px;
  min-height: 28px;
}

popover button:hover {
  background-color: alpha(@accent_primary, 0.18);
  border-color: alpha(@accent_border, 0.35);
  color: @fg_primary;
}

popover button.bx-menu-active {
  background-color: @accent_soft;
  border-color: @accent_border;
  color: @accent_text;
  font-weight: 700;
}

popover button.bx-danger-btn {
  color: @danger_color;
}

popover button.bx-danger-btn:hover {
  background-color: alpha(@danger_color, 0.16);
  border-color: alpha(@danger_color, 0.35);
}

.bx-drop-hover {
  background-color: @accent_soft;
  outline: 2px solid @accent_border;
  outline-offset: -2px;
  border-radius: 8px;
}

.bx-quick-filter-bar {
  background-color: @bg_toolbar;
  border-bottom: 1px solid @border_subtle;
  padding: 5px 10px;
}

.bx-hash-match {
  background-color: alpha(#22c55e, 0.18);
  border: 1px solid alpha(#22c55e, 0.55);
  color: #4ade80;
  border-radius: 6px;
  padding: 4px 10px;
  font-weight: 700;
}

.bx-hash-mismatch {
  background-color: alpha(@danger_color, 0.18);
  border: 1px solid alpha(@danger_color, 0.55);
  color: @danger_color;
  border-radius: 6px;
  padding: 4px 10px;
  font-weight: 700;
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
