//! Help pages the app links to, by path under `docs/src` (with an optional `#heading`). Every
//! constant here is checked by the tests, so a renamed page or heading fails the build's tests
//! instead of leaving a dead Help link.

// A catalogue of linkable places; the tests check every one exists, even those the app doesn't link to yet.
#![allow(dead_code)]

pub const HOME: &str = "index.md";
pub const QUICK_START: &str = "getting-started/quick-start.md";
pub const INTERFACE: &str = "getting-started/interface.md";
pub const TOOLBAR: &str = "getting-started/interface.md#toolbar";
pub const SCANNING: &str = "getting-started/scanning.md";
pub const WHILE_SCANNING: &str = "getting-started/scanning.md#while-it-scans";
pub const RESULTS: &str = "getting-started/results.md";
pub const SIZES: &str = "disk-usage/sizes.md";
pub const PERCENTAGES: &str = "disk-usage/sizes.md#percentages";
pub const SIZE_METRIC: &str = "disk-usage/sizes.md#size-on-disk-and-logical-size";
pub const CLOUD_FILES: &str = "disk-usage/cloud-files.md";
pub const SYSTEM_FILES: &str = "disk-usage/system-files.md";
pub const FORMATS: &str = "reference/formats.md";
pub const FILE_TYPES: &str = "disk-usage/file-types.md#the-file-types-list";
pub const UNREADABLE: &str = "disk-usage/hidden-and-unreadable.md#unreadable-folders-and-files";
pub const TREEMAP: &str = "views/treemap.md";
pub const MAP_SUMMARY: &str = "views/treemap.md#the-summary-under-the-map";
pub const TREEMAP_NAV: &str = "views/treemap-navigation.md";
pub const ZOOM_TO_SELECTION: &str = "views/treemap-navigation.md#zooming-to-the-selection";
pub const BACK_FORWARD: &str = "views/treemap-navigation.md#back-and-forward";
pub const SUNBURST: &str = "views/sunburst.md";
pub const TREE: &str = "views/directory-tree.md";
pub const BROWSER: &str = "views/file-browser.md";
pub const FILE_MANAGER: &str = "views/file-manager.md";
pub const WORKSPACES: &str = "views/file-manager.md#workspaces";
pub const ANALYSIS_DOCK: &str = "views/file-manager.md#the-analysis-dock";
pub const COLOR_MODES: &str = "views/color-modes.md";
pub const FILTERING: &str = "filtering/overview.md";
pub const HIGHLIGHT_OR_ONLY: &str = "filtering/overview.md#highlight-or-only-matches";
pub const CATEGORIES: &str = "filtering/categories.md";
pub const SYNTAX: &str = "filtering/syntax.md";
pub const EXAMPLES: &str = "filtering/examples.md";
pub const SEQUENCES: &str = "filtering/sequences.md";
pub const PRESETS: &str = "filtering/presets.md";
pub const SCAN_FILTERS: &str = "filtering/scan-filters.md";
pub const HISTOGRAM: &str = "analysis/sizes.md";
pub const DUPLICATES: &str = "analysis/duplicates.md";
pub const DUPLICATES_HOW: &str = "analysis/duplicates.md#how-detection-works";
pub const SNAPSHOTS: &str = "analysis/snapshots.md";
pub const AI_MODELS: &str = "views/ai-models.md";
pub const ASK_AI: &str = "views/ask-ai.md";
pub const LAB: &str = "views/model-lab.md";
pub const FILE_OPERATIONS: &str = "analysis/file-operations.md";
pub const SETTINGS: &str = "settings/reference.md";
pub const SETTINGS_GENERAL: &str = "settings/reference.md#general";
pub const SETTINGS_FILES: &str = "settings/reference.md#files";
pub const SETTINGS_APPS: &str = "settings/reference.md#apps--file-associations";
pub const SETTINGS_FILTERING: &str = "settings/reference.md#filtering";
pub const SETTINGS_FOLDER_LIST: &str = "settings/reference.md#folder-list";
pub const SETTINGS_TREEMAP: &str = "settings/reference.md#treemap";
pub const SETTINGS_ADVANCED: &str = "settings/reference.md#advanced";
pub const SETTINGS_CLOUD: &str = "settings/reference.md#cloud-storage";
pub const SETTINGS_PREVIEWS: &str = "settings/reference.md#previews--thumbnails";
pub const MAC_PERMISSIONS: &str = "getting-started/macos-permissions.md";
pub const MAC_FULL_DISK_ACCESS: &str = "getting-started/macos-permissions.md#full-disk-access";
pub const MAC_APP_MANAGEMENT: &str = "getting-started/macos-permissions.md#app-management";
pub const MAC_AUTOMATION: &str = "getting-started/macos-permissions.md#automation-finder";
pub const ADMINISTRATOR: &str = "settings/administrator.md";
pub const LICENSING: &str = "settings/licensing.md";
pub const KEYBOARD: &str = "reference/keyboard.md";
pub const MOUSE: &str = "reference/mouse.md";
pub const TROUBLESHOOTING: &str = "troubleshooting/index.md";
pub const WHATS_NEW: &str = "about/whats-new.md";
pub const ABOUT: &str = "about/about.md";

/// Every constant above, for the tests.
#[cfg(test)]
pub const ALL: &[&str] = &[
    HOME, QUICK_START, INTERFACE, TOOLBAR, SCANNING, WHILE_SCANNING, RESULTS, SIZES, PERCENTAGES, SIZE_METRIC, CLOUD_FILES, SYSTEM_FILES, FORMATS, FILE_TYPES, UNREADABLE,
    TREEMAP, MAP_SUMMARY, TREEMAP_NAV, ZOOM_TO_SELECTION, BACK_FORWARD, SUNBURST, TREE, BROWSER, FILE_MANAGER, WORKSPACES, ANALYSIS_DOCK, COLOR_MODES, FILTERING, HIGHLIGHT_OR_ONLY,
    CATEGORIES, SYNTAX, EXAMPLES, SEQUENCES, PRESETS, SCAN_FILTERS, HISTOGRAM, DUPLICATES, DUPLICATES_HOW, SNAPSHOTS, AI_MODELS, ASK_AI, LAB,
    FILE_OPERATIONS, SETTINGS, SETTINGS_GENERAL, SETTINGS_FILES, SETTINGS_APPS, SETTINGS_FILTERING, SETTINGS_FOLDER_LIST, SETTINGS_TREEMAP,
    SETTINGS_ADVANCED, SETTINGS_CLOUD, SETTINGS_PREVIEWS, MAC_PERMISSIONS, MAC_FULL_DISK_ACCESS, MAC_APP_MANAGEMENT, MAC_AUTOMATION, ADMINISTRATOR, LICENSING, KEYBOARD, MOUSE, TROUBLESHOOTING, WHATS_NEW, ABOUT,
];
