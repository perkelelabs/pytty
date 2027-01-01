//! The configuration file: one TOML file with compiled-in defaults for everything, profiles,
//! colour schemes and hot reload. See `docs/config.md` for every option and
//! `docs/core-api.md` for the API.
//!
//! Location: `$XDG_CONFIG_HOME/pytty/config.toml` (default `~/.config/pytty/config.toml`)
//! on macOS and Linux, `%APPDATA%\pytty\config.toml` on Windows. Colour scheme files live in
//! `themes/` next to it. State (session restore, recent searches) never goes in the config:
//! it belongs in [`Config::state_dir`].

mod auto;
mod check;
mod command;
mod diagnostic;
mod entries;
pub(crate) mod file;
mod link_open;
mod link_rules;
mod pages;
mod private_fs;
mod problems;
mod profile_choices;
pub(crate) mod profiles;
#[cfg(test)]
mod reference;
pub mod schema;
pub(crate) mod schemes;
mod search;
mod triggers;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use etcetera::BaseStrategy;
use pytty_frame::Rgb;
use pytty_vt::{CursorStyle, GridSize, OptionAsAlt};
use serde::{Deserialize, Serialize};

pub use auto::{AutoProfiles, PaneContext, ProfileRule};
pub use command::{COMMAND_OPTIONS, ProgramError, split_command_line};
pub use diagnostic::ConfigDiagnostic;
pub use entries::{EntryField, EntryFieldKind, EntryKind, EntryValues, FieldProblem, check_regex};
pub use file::{ConfigFile, ConfigWatcher};
pub(crate) use link_open::PLACEHOLDERS;
pub use link_open::{
    LinkExit, LinkKind, LinkOpenConfig, LinkOpener, OpenItem, OpenPlace, OpenWith,
};
pub use link_rules::{LinkActionName, LinkRuleConfig};
pub use pages::{
    MACHINES_PAGE, PREFIX_OPTION_KEY, SETTINGS_PAGES, SettingsPageDef, SettingsPageKind,
    settings_page, settings_page_for_entry, settings_page_for_option,
};
pub use private_fs::{create_private_dir, read_state, write_private, write_state};
pub(crate) use private_fs::{read_state_in, write_state_in};
pub use problems::{BannerMore, ConfigProblem, FixConfirmation, ProblemBanner, ProblemFix};
pub use profile_choices::ProfileChoices;
pub use profiles::{PROFILES_DESCRIPTION, ProfileUses, split_profile_key};
pub use schema::{
    Choice, ConfigOption, ConfigValue, OptionKind, PercentOrCount, is_color_override_section,
};
pub use schemes::{
    ColorScheme, SchemeColor, SchemeInfo, builtin_scheme, check_new_scheme, check_scheme_name,
    color_schemes, create_scheme, delete_scheme, import_itermcolors, import_scheme,
    load_color_schemes, load_scheme_file, save_scheme, scheme_colors, scheme_theme,
    set_scheme_color,
};
pub use search::OptionMatch;
pub use triggers::{Trigger, TriggerAction, TriggerActionName, TriggerConfig};

use crate::action::{
    Action, Binding, KeyBindings, KeyChord, KeySequence, Platform, ProfileSendBindings, Shortcut,
};
use crate::session::SessionConfig;
use crate::theme::Theme;
use schema::{SectionInfo, Setting, choice, float, int, section};

/// A commented config file listing the options, written when the user first opens it.
pub const TEMPLATE: &str = include_str!("config_template.toml");

/// The whole configuration. Every field has a default, so an empty file is valid.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Profile used for new sessions; `None` uses the top-level settings.
    pub default_profile: Option<String>,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub terminal: TerminalConfig,
    pub theme: ThemeConfig,
    /// Colours over the scheme, in both appearances.
    pub colors: ColorLayer,
    /// Colours over `colors` while the appearance is dark.
    pub dark_colors: ColorLayer,
    /// Colours over `colors` while the appearance is light.
    pub light_colors: ColorLayer,
    pub hotkey: HotkeyConfig,
    pub notifications: NotificationsConfig,
    pub clipboard: ClipboardConfig,
    pub links: LinksConfig,
    pub badge: BadgeConfig,
    pub background: BackgroundConfig,
    pub restore: RestoreConfig,
    pub startup: StartupConfig,
    pub shell_integration: ShellIntegrationConfig,
    pub images: ImagesConfig,
    pub keys: KeysConfig,
    pub sidebar: SidebarConfig,
    pub cluster: ClusterConfig,
    pub web: WebConfig,
    pub agent_commands: AgentCommandsConfig,
    pub profiles: BTreeMap<String, Profile>,
    /// `"shortcut" = "action"`, layered over the platform defaults. `"unbind"` removes one.
    pub keybindings: BTreeMap<String, String>,
    /// `[[triggers]]`: regexes matched against output, with actions.
    pub triggers: Vec<TriggerConfig>,
    /// `[[hosts]]`: remote machines reached through `tyttyy serve`.
    pub hosts: Vec<HostConfig>,
    #[serde(skip)]
    source: Source,
}

/// One `[[hosts]]` entry: a machine whose terminal sessions are owned by `tyttyy`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostConfig {
    /// Short name used by `pytty new-tab --host <name>`.
    pub name: String,
    /// Transport command; defaults to `["ssh", "<name>", "tyttyy", "serve"]`.
    pub transport: Option<Vec<String>>,
    /// The program of this computer that moves the programs of a tab to this machine and back
    /// (ADR 0038). Without it only tabs with no program can move.
    pub move_command: Option<Vec<String>>,
    /// Attempt UDP transport upgrade after SSH handshake.
    pub udp: bool,
    /// Predictive echo latency threshold in milliseconds.
    pub predictive_echo_ms: u32,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            transport: None,
            move_command: None,
            udp: true,
            predictive_echo_ms: 50,
        }
    }
}

impl HostConfig {
    /// Transport argv to launch `tyttyy serve` on this host.
    pub fn transport_command(&self) -> Vec<String> {
        if let Some(cmd) = &self.transport
            && !cmd.is_empty()
        {
            return cmd.clone();
        }
        vec![
            "ssh".to_owned(),
            self.name.clone(),
            "tyttyy".to_owned(),
            "serve".to_owned(),
        ]
    }
}

section! {
    /// `[font]`: the terminal font. Converted for the renderer by [`Config::font_config`].
    pub struct FontConfig {
        /// Font family; unset uses the platform's monospace font.
        family: Option<String> = None, "Family", OptionKind::FontFamily;
        /// Families tried in order for characters the main font lacks.
        fallback: Vec<String> = Vec::new(), "Fallback families";
        /// Size in points.
        size: f32 = pytty_text::FontConfig::default().size, "Size", float(4.0, 72.0);
        /// Weight of regular text, 100 (thin) to 900 (black); 400 is normal.
        weight: u16 = 400, "Weight", int(100, 900);
        /// Weight of bold text.
        bold_weight: u16 = 700, "Bold weight", int(100, 900);
        /// Use the font's programming ligatures.
        ligatures: bool = true, "Ligatures";
        /// Extra OpenType features, e.g. `"ss01"`, `"cv05=2"`, `"-zero"`.
        features: Vec<String> = Vec::new(), "Font features";
        /// Font files loaded before system fonts, so their families win; `~` is your home.
        files: Vec<String> = Vec::new(), "Font files";
        /// Multiplier on the font's natural line height.
        line_height: f32 = 1.0, "Line height", float(0.5, 3.0);
        /// Multiplier on the cell width.
        cell_width: f32 = 1.0, "Cell width", float(0.5, 3.0);
        /// Draw box drawing, block, braille and powerline characters so they join seamlessly.
        builtin_box_drawing: bool = true, "Built-in box drawing";
        /// Thicken glyph strokes (macOS font smoothing, emboldening elsewhere); unset follows the platform (macOS: the system's font smoothing setting; elsewhere off).
        thicken: Option<bool> = None, "Thicken strokes";
        /// Family for bold text; unset uses `family` (bold synthesized if it has none).
        bold_family: Option<String> = None, "Bold family", OptionKind::FontFamily;
        /// Family for italic text; unset uses `family`.
        italic_family: Option<String> = None, "Italic family", OptionKind::FontFamily;
        /// Family for bold italic text; unset uses `italic_family`, then `bold_family`.
        bold_italic_family: Option<String> = None, "Bold italic family", OptionKind::FontFamily;
        /// Variable font axes for every style, e.g. `"wdth=87.5"`, `"CASL=1"`; weights come from `weight` and `bold_weight`.
        variations: Vec<String> = Vec::new(), "Font variations";
    }
}

choice! {
    /// When panes show a title bar.
    pub enum PaneTitleBars {
        Split => "split", "With split panes";
        Always => "always", "Always";
        Never => "never", "Never";
    }
}

choice! {
    /// When the menu bar shows.
    pub enum MenuBarMode {
        Alt => "alt", "With the Alt key";
        Always => "always", "Always";
        Never => "never", "Never";
    }
}

choice! {
    /// How tabs are ordered within a window.
    pub enum TabOrder {
        Manual => "manual", "Manual";
        Attention => "attention", "Attention";
    }
}

choice! {
    /// Whether each new tab starts split into two panes.
    pub enum NewTabSplit {
        Off => "off", "Off";
        Right => "right", "Side by side";
        Down => "down", "Stacked";
    }
}

section! {
    /// `[window]`.
    pub struct WindowConfig {
        /// Width of a new window in cells, also of a restored window when `[restore] window_frame` is `default`.
        columns: u16 = 100, "Columns", int(10, 1000);
        /// Height of a new window in cells, also of a restored window when `[restore] window_frame` is `default`.
        rows: u16 = 30, "Rows", int(4, 500);
        /// Space around the grid, in points.
        padding: u16 = 6, "Padding", int(0, 100);
        /// Background opacity, 0.0 (clear) to 1.0 (opaque).
        opacity: f32 = 1.0, "Opacity", float(0.0, 1.0);
        /// Blur what shows through a translucent background (where the platform can).
        blur: bool = false, "Blur background";
        /// Dim split panes other than the tab's focused one: a veil of the background colour at this opacity; 0.0 is off.
        dim_inactive_panes: f32 = 0.25, "Dim inactive panes", float(0.0, 1.0);
        /// Ask before closing a window with running programs.
        confirm_close: bool = true, "Confirm close";
        /// Seconds to keep a closed pane, tab or window running so Undo Close can bring it back; 0 turns undo off.
        undo_close_seconds: u32 = 10, "Undo close timeout (s)", int(0, 3600);
        /// Keep tabs in manual order, or group them by their most urgent pane. Blocked tabs come first, followed by error, done, and the rest. Each group keeps its manual order.
        tab_order: TabOrder = TabOrder::Manual, "Tab order";
        /// Start each new tab split into two panes, focusing the first pane. `off`: a single pane; `right`: two panes side by side; `down`: two panes stacked.
        new_tab_split: NewTabSplit = NewTabSplit::Off, "Split new tabs";
        /// Share of the tab given to the first pane when `new_tab_split` is enabled (0.6 is 60/40).
        new_tab_split_ratio: f32 = 0.6, "New tab split ratio", float(0.1, 0.9);
        /// A title bar on each pane: drag it to move the pane, click its pin to show the pane in every tab. `split`: while a tab shows more than one pane.
        pane_title_bars: PaneTitleBars = PaneTitleBars::Split, "Pane title bars";
        /// Linux: when the menu bar (File, Edit, View, Profiles, Window, Help) shows. `alt`: a tap of the Alt key shows it over the top row, and the terminal keeps its size; `always`: it has its own row above the tabs; `never`: stays hidden and ignores Alt taps.
        menu_bar: MenuBarMode = MenuBarMode::Alt, "Menu bar";
        /// Show the buttons in the tab bar (Show Spaces, New Space and New Tab on macOS and Linux; the New Tab and Settings buttons on Windows).
        tab_bar_buttons: bool = true, "Show tab bar buttons";
    }
}

choice! {
    /// The cursor shape.
    pub enum CursorStyleName {
        Block => "block", "Block";
        Bar => "bar", "Bar";
        Underline => "underline", "Underline";
    }
}

choice! {
    /// Which macOS Option keys act as Alt/Meta.
    pub enum OptionAsAltName {
        None => "none", "Neither";
        Left => "left", "Left";
        Right => "right", "Right";
        Both => "both", "Both";
    }
}

const fn default_scrollback_mb() -> u32 {
    if cfg!(target_os = "ios") { 4 } else { 64 }
}

section! {
    /// `[terminal]`.
    pub struct TerminalConfig {
        /// The program that each new terminal starts, then its arguments, one in each item. Each argument goes to the program as it is: no shell splits it at spaces. Empty: your login shell.
        command: Vec<String> = Vec::new(), "Command";
        /// Starting directory; `~` is your home (the default).
        cwd: Option<String> = None, "Working directory";
        /// Extra environment variables. Keep secrets out: use your shell profile or a keychain.
        env: BTreeMap<String, String> = BTreeMap::new(), "Environment", OptionKind::Environment;
        /// Scrollback memory budget per session, in MiB; 0 keeps no scrollback.
        scrollback_mb: u32 = default_scrollback_mb(), "Scrollback (MiB)", int(0, 65536);
        /// Cursor shape.
        cursor_style: CursorStyleName = CursorStyleName::Block, "Cursor style";
        /// Blink the cursor.
        cursor_blink: bool = false, "Blinking cursor";
        /// Highlight the cursor's row (colour: `colors.cursor_guide`).
        cursor_guide: bool = false, "Cursor guide";
        /// Show when each line was printed, in a column at the right of the pane: the
        /// terminal is 10 columns narrower. No times show while a full-screen program (vim,
        /// less, tmux) uses the alternate screen or while the pane is an agent pane.
        /// `toggle_timestamps` changes one pane.
        timestamps: bool = false, "Timestamps";
        /// With timestamps: a line printed in the same second as the line above it shows two
        /// thin vertical lines (a ditto mark) in place of the same time, so you see where a
        /// burst of output ends. Off: such lines show nothing.
        timestamp_repeat_mark: bool = true, "Timestamp repeat mark";
        /// macOS: which Option keys act as Alt/Meta instead of typing special characters.
        option_as_alt: OptionAsAltName = OptionAsAltName::None, "Option as Alt";
        /// Close a pane when its program ends. Your login shell or the command of the settings does not close its pane when it ends less than 3 seconds after it starts, before you type in it: the pane shows why it ended, and the command gives its place to your login shell. The program of a link also does not close its pane then, but only when it ends with an error.
        close_on_exit: bool = true, "Close on exit";
        /// Treat grapheme clusters (emoji sequences, combining marks) as one character (mode 2027).
        grapheme_clustering: bool = true, "Grapheme clustering";
        /// Bold text in colours 0-7 uses the bright variants.
        bold_is_bright: bool = false, "Bold is bright";
        /// Raise text to this WCAG contrast ratio against its background; 1.0 is off, 4.5 is AA.
        minimum_contrast: f32 = 1.0, "Minimum contrast", float(1.0, 21.0);
        /// Milliseconds within which clicks count as double and triple clicks.
        double_click_ms: u32 = 500, "Double-click time (ms)", int(100, 2000);
    }
}

choice! {
    /// Which colours to use: dark by default, light, or follow the system's appearance.
    pub enum AppearanceMode {
        Dark => "dark", "Dark";
        Light => "light", "Light";
        System => "system", "Follow System";
    }
}

section! {
    /// `[theme]`: colour schemes for the dark and light appearance.
    pub struct ThemeConfig {
        /// Always use the dark or light scheme, or follow the system's light/dark appearance.
        appearance: AppearanceMode = AppearanceMode::Dark, "Appearance";
        /// Colour scheme in dark mode: a built-in name or a file in `themes/`.
        dark: String = "pytty-dark".to_owned(), "Dark scheme", OptionKind::ColorScheme;
        /// Colour scheme in light mode.
        light: String = "pytty-light".to_owned(), "Light scheme", OptionKind::ColorScheme;
    }
}

section! {
    /// Colours as written in the file: `#rrggbb`, `#rgb`, `rgb:rr/gg/bb` or X11 names. Unset
    /// entries keep what the layer below says. Used for `[colors]`, `[dark_colors]`,
    /// `[light_colors]`, profiles and scheme files.
    pub struct ColorLayer {
        /// Text colour.
        foreground: Option<String> = None, "Foreground", OptionKind::Color;
        /// Background colour.
        background: Option<String> = None, "Background", OptionKind::Color;
        /// Cursor colour; unset uses the colour of the text under it.
        cursor: Option<String> = None, "Cursor", OptionKind::Color;
        /// Text under a block cursor; unset uses the background.
        cursor_text: Option<String> = None, "Cursor text", OptionKind::Color;
        /// Selected text; unset keeps the text colour.
        selection_foreground: Option<String> = None, "Selection text", OptionKind::Color;
        /// Selection background; default `#1f3a5c` (dark) or `#b3d7ff` (light).
        selection_background: Option<String> = None, "Selection", OptionKind::Color;
        /// The 16 ANSI colours (0-7 normal, 8-15 bright); fewer entries set a prefix.
        palette: Vec<String> = Vec::new(), "ANSI colours", OptionKind::ColorList;
        /// Further palette entries by index, 0-255, e.g. `{ 208 = "#ff8700" }`.
        palette_overrides: BTreeMap<u8, String> = BTreeMap::new(), "Palette overrides";
        /// Search matches.
        search_match: Option<String> = None, "Search match", OptionKind::Color;
        /// The selected search match.
        search_match_active: Option<String> = None, "Current search match", OptionKind::Color;
        /// Badge text; unset uses the foreground.
        badge: Option<String> = None, "Badge", OptionKind::Color;
        /// The cursor guide (`terminal.cursor_guide`); default `#a6e8ff`.
        cursor_guide: Option<String> = None, "Cursor guide", OptionKind::Color;
    }
}

choice! {
    /// The corner a badge sits in.
    pub enum BadgeCorner {
        TopRight => "top-right", "Top Right";
        TopLeft => "top-left", "Top Left";
        BottomRight => "bottom-right", "Bottom Right";
        BottomLeft => "bottom-left", "Bottom Left";
    }
}

section! {
    /// `[badge]`: the large label in a pane's corner (profile `badge`, scripting, OSC 1337).
    pub struct BadgeConfig {
        /// Badge opacity, 0.0 to 1.0 (its colour is `colors.badge`).
        opacity: f32 = 0.25, "Badge opacity", float(0.0, 1.0);
        /// Corner it sits in.
        position: BadgeCorner = BadgeCorner::TopRight, "Badge position";
    }
}

choice! {
    /// How a background image fills the pane.
    pub enum ImageFitName {
        Cover => "cover", "Fill (crop)";
        Contain => "contain", "Fit";
        Stretch => "stretch", "Stretch";
        Tile => "tile", "Tile";
    }
}

section! {
    /// `[background]`: an image under the text.
    pub struct BackgroundConfig {
        /// Image file (PNG, JPEG...) under the text; `~` is your home. Unset: none.
        image: Option<String> = None, "Background image";
        /// How much the image covers the background colour, 0.0 to 1.0 (window opacity applies on top).
        opacity: f32 = 0.5, "Image opacity", float(0.0, 1.0);
        /// How the image fills the pane.
        fit: ImageFitName = ImageFitName::Cover, "Image fit";
    }
}

choice! {
    /// Where the hotkey window appears.
    pub enum HotkeyPosition {
        Top => "top", "Top";
        Bottom => "bottom", "Bottom";
        Left => "left", "Left";
        Right => "right", "Right";
        Center => "center", "Center";
        Fullscreen => "fullscreen", "Full Screen";
    }
}

choice! {
    /// Which screen the hotkey window appears on.
    pub enum HotkeyScreen {
        Pointer => "pointer", "Screen with Pointer";
        Focused => "focused", "Screen with Focused Window";
        Primary => "primary", "Primary Screen";
    }
}

section! {
    /// `[hotkey]`: the dropdown ("quake") window toggled by a global shortcut.
    pub struct HotkeyConfig {
        /// Global shortcut that shows and hides the hotkey window; empty (the default) keeps the
        /// hotkey window off until you set one.
        shortcut: String = String::new(), "Shortcut", OptionKind::Shortcut;
        /// Screen edge it slides in from, or centred or full screen.
        position: HotkeyPosition = HotkeyPosition::Top, "Position";
        /// Screen it appears on.
        screen: HotkeyScreen = HotkeyScreen::Pointer, "Screen";
        /// A share of the screen in %, or a number of rows. Never more than the screen.
        height: Option<PercentOrCount> = None, "Height", OptionKind::PercentOrCount { unit: "rows" };
        /// A share of the screen in %, or a number of columns; timestamps take 10 of them. Never
        /// more than the screen.
        width: Option<PercentOrCount> = None, "Width", OptionKind::PercentOrCount { unit: "columns" };
        /// Slide animation length in milliseconds; 0 turns it off: it shows and hides at once.
        animation_ms: u32 = 150, "Animation (ms)", int(0, 1000);
        /// Hide it when another window gets focus.
        hide_on_focus_loss: bool = true, "Hide on focus loss";
        /// Show it on every workspace / Space and over full-screen apps. Not on Windows yet.
        all_workspaces: bool = true, "On all workspaces";
        /// Profile that the hotkey window uses. None: the default profile.
        profile: Option<String> = None, "Profile", OptionKind::Profile;
    }
}

impl HotkeyPosition {
    /// The height and the width of the hotkey window at this position when `[hotkey]` sets
    /// neither: 80 % of the screen both ways, and the whole screen at `fullscreen`.
    pub fn default_size(self) -> (PercentOrCount, PercentOrCount) {
        let share = match self {
            Self::Fullscreen => 100,
            _ => 80,
        };
        (
            PercentOrCount::Percent(share),
            PercentOrCount::Percent(share),
        )
    }
}

impl HotkeyConfig {
    /// The height in effect: `height`, else the default of `position`.
    pub fn height_in_effect(&self) -> PercentOrCount {
        self.height.unwrap_or(self.position.default_size().0)
    }

    /// The width in effect: `width`, else the default of `position`.
    pub fn width_in_effect(&self) -> PercentOrCount {
        self.width.unwrap_or(self.position.default_size().1)
    }
}

choice! {
    /// What the terminal bell (BEL) does.
    pub enum BellStyle {
        Sound => "sound", "Sound";
        Visual => "visual", "Flash";
        Both => "both", "Sound and Flash";
        None => "none", "Nothing";
    }
}

section! {
    /// `[notifications]`.
    pub struct NotificationsConfig {
        /// Show desktop notifications programs send (OSC 9, OSC 777).
        desktop: bool = true, "Program notifications";
        /// Notify when an agent finishes (OSC 7501 `done`).
        agent_finished: bool = false, "Agent finished";
        /// Notify when a command that ran at least this many seconds finishes; 0 is off. Needs shell integration.
        long_command_seconds: u32 = 10, "Long command finished (s)", int(0, 86_400);
        /// Only notify while the pane is not focused.
        only_when_unfocused: bool = true, "Only when unfocused";
        /// What the bell does.
        bell: BellStyle = BellStyle::Sound, "Bell";
        /// Ask for attention (bounce the Dock icon, flash the taskbar) when a background window rings.
        bell_attention: bool = true, "Bell requests attention";
    }
}

choice! {
    /// Whether programs may read the clipboard through OSC 52.
    pub enum Osc52Read {
        Ask => "ask", "Ask";
        Deny => "deny", "Never";
        Allow => "allow", "Always";
    }
}

section! {
    /// `[clipboard]`.
    pub struct ClipboardConfig {
        /// Copy selected text as soon as it is selected (Linux always fills the primary selection too).
        copy_on_select: bool = true, "Copy on select";
        /// Ask before a multi-line paste that the program would run at once. zsh, fish and most editors take a paste as text, so pytty does not ask there.
        confirm_paste: bool = true, "Confirm risky paste";
        /// Programs reading the clipboard through OSC 52.
        osc52_read: Osc52Read = Osc52Read::Ask, "Clipboard reads (OSC 52)";
        /// Let programs write the clipboard through OSC 52 (e.g. copying in remote vim or tmux).
        osc52_write: bool = true, "Clipboard writes (OSC 52)";
    }
}

section! {
    /// `[links]`: smart selection rules and the editor for semantic history.
    pub struct LinksConfig {
        /// Command that opens the config file and the files that you click, but not folders and images: `{path}`, `{line}` and `{column}` are filled in; empty uses the default application of the system. A rule of `links.open` can select another program for a file that you click.
        editor: String = String::new(), "Editor";
        /// Run the editor in a new tab (for terminal editors such as vim).
        editor_in_terminal: bool = false, "Editor runs in a tab";
        /// Detached commands for OSC 8 hyperlinks, keyed by lowercase URI scheme, e.g. `{ issue = ["tracker", "open", "{url}"] }`.
        /// Each argument keeps its spacing. `{url}` expands to the original URI in arguments only. With no placeholder the URI is appended.
        handlers: BTreeMap<String, Vec<String>> = BTreeMap::new(), "Hyperlink handlers";
        /// Extra `[[links.rules]]` (name, regex, then url or action), tried before the built-in ones.
        /// The file action checks the local disk only when the last OSC 7 directory is local or no host was reported. OSC 8 links work on any host.
        rules: Vec<LinkRuleConfig> = Vec::new(), "Rules";
        /// `[[links.open]]` rules (name, kind, pattern, open, program): the first one that matches a link selects what opens it.
        open: Vec<LinkOpenConfig> = Vec::new(), "Open Links";
    }
}

section! {
    /// A command to run when the app starts.
    pub struct StartupConfig {
        /// Program and arguments to run detached once after the initial windows are ready, including session restore.
        /// Empty disables it. A bare program is found on the app's PATH. The command gets the app's scripting socket when available.
        run: Vec<String> = Vec::new(), "Startup command";
    }
}

choice! {
    /// Where a restored window opens (`restore.window_frame`).
    pub enum RestoredFrame {
        Last => "last", "Last size and position";
        DefaultSize => "default", "Default size";
    }
}

/// Default foreground commands skipped when restoring running commands after a reboot.
/// Destructive, one-shot, privilege-escalation, build/package, and bare-shell helper
/// commands are excluded so they never re-run blindly.
pub fn default_skip_commands() -> Vec<String> {
    [
        "rm",
        "rmdir",
        "mv",
        "cp",
        "dd",
        "mkfs",
        "shred",
        "wipefs",
        "fdisk",
        "parted",
        "kill",
        "killall",
        "pkill",
        "reboot",
        "poweroff",
        "shutdown",
        "halt",
        "sudo",
        "su",
        "doas",
        "passwd",
        "chmod",
        "chown",
        "git",
        "cargo",
        "rustc",
        "just",
        "make",
        "cmake",
        "ninja",
        "npm",
        "pnpm",
        "yarn",
        "pip",
        "pip3",
        "uv",
        "dnf",
        "apt",
        "apt-get",
        "pacman",
        "rpm",
        "flatpak",
        "podman",
        "docker",
        "systemctl",
        "time",
        "nice",
        "nohup",
        "timeout",
        "xargs",
        "watch",
        "strace",
        "ltrace",
        "clear",
        "exit",
        "logout",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

section! {
    /// `[restore]`: windows, tabs and splits come back at the next launch.
    pub struct RestoreConfig {
        /// Reopen the windows of the last session at launch, with their tabs, splits, directories and maximized or full screen state, and with the size and place that `window_frame` gives them: the windows open at quit, or the last window you closed when pytty ended with it (saved in the private state directory, never in the config).
        enabled: bool = true, "Restore windows";
        /// Where a restored window opens. `last`: with the size that it had, and on its screen at its place where the desktop permits. `default`: as a new window, with the Columns and Rows of the Window settings. A maximized or full screen window keeps that state.
        window_frame: RestoredFrame = RestoredFrame::Last, "Restored windows";
        /// Also restore each terminal's screen and scrollback. Off by default: scrollback can hold secrets, and it is stored unencrypted in the state directory (private to you: 0700 directory and 0600 files on macOS and Linux, your per-user folder on Windows).
        contents: bool = false, "Restore terminal contents";
        /// Keep the programs in the panes running when the app quits, crashes or is updated, and show them again at the next launch (macOS and Linux, on Windows only the terminals on a server; needs `enabled`). Uses the standalone `tyttyy` backend when installed and falls back to the bundled `pytty-ptyd` daemon; while no app runs it keeps the end of each program's output (4 MiB) and the terminal's screen and scrollback. Closing a pane, tab or window ends its programs as always, except the close button (or Alt+F4) of the last window on Linux and Windows, which quits as Quit does when programs run on; `quit_and_end_programs` quits and ends them all. Off: programs end with the app.
        processes: bool = true, "Keep programs running";
        /// Show a terminal that starts somewhere else, for example in the web version or in pytty on another computer, as a new tab here too: each running `tyttyy` session of this computer and of the `[[hosts]]` that no pane shows gets a tab, without a change of what is on screen. pytty connects to all `[[hosts]]` at launch. The tab shows the same terminal, so closing it ends the program for all. Needs `enabled` and `processes`: without them, quitting would end the terminals of the others. It is always on with `[cluster]`.
        show_new_sessions: bool = false, "Show terminals opened elsewhere";
        /// Omit panes running these foreground program names at save time, including their scrollback. Names match exactly (on Windows, case and a final `.exe` are optional). On macOS a program has two names, and either one matches: the name of the file that runs (`2.1.345` for the `claude` of the installer, `node` for `pi`) and the name that started it (`argv[0]`: `claude`, or the title that `pi` sets). An unknown foreground program is kept.
        skip: Vec<String> = Vec::new(), "Skip foreground programs";
        /// Restart each pane's command and environment when its process is no longer running (for example after a restart of the computer). Both panes started with a custom command or environment and foreground programs running inside a shell are saved unencrypted in the private state directory (0700 directory and 0600 files on macOS and Linux, your per-user folder on Windows) with their non-ephemeral environment changes. Turn this off if you do not want command lines or per-pane environment variables saved to disk. Commands listed in `skip_commands` are not restarted, and neither are the programs that `quit_and_end_programs` ended.
        commands: bool = true, "Restore running commands";
        /// Foreground command names that are not restarted by `commands` (destructive, one-shot, or privilege-escalation tools). Names match the command basename (on Windows, case and `.exe` are optional). Panes explicitly launched with a custom command still come back.
        skip_commands: Vec<String> = default_skip_commands(), "Skip commands on restore";
    }
}

section! {
    /// `[shell_integration]`: shells report prompts, commands and directories by themselves.
    pub struct ShellIntegrationConfig {
        /// Load pytty's integration into zsh, bash 4.4+, fish, nushell and PowerShell automatically (nothing to install). On other machines: zsh and bash.
        enabled: bool = true, "Shell integration";
        /// What shells report: `marks` (prompts and commands), `cwd` (directory), `host` (user@host), `title`.
        features: Vec<String> = crate::shell_integration::FEATURES.iter().map(|f| (*f).to_owned()).collect(), "Features";
    }
}

choice! {
    /// What happens when a program sends a file to download (iTerm2 `it2dl`, OSC 1337 File).
    pub enum DownloadPolicy {
        Ask => "ask", "Ask";
        Deny => "deny", "Never";
    }
}

section! {
    /// `[images]`: inline images (kitty graphics, iTerm2 images, sixel).
    pub struct ImagesConfig {
        /// Memory for inline images per screen, in MiB; the oldest are dropped when it runs out. 0 turns inline images off.
        memory_limit_mb: u32 = u32::try_from(pytty_vt::DEFAULT_IMAGE_MEMORY >> 20).unwrap_or(320), "Image memory (MiB)", int(0, 65_536);
        /// Files programs send to download: `ask` before saving, or `deny` them.
        downloads: DownloadPolicy = DownloadPolicy::Ask, "Downloads";
    }
}

/// The default of `[keys] prefix` on each platform (ADR 0033): the choice of the owner, not
/// the `ctrl+b` of tmux and herdr. It starts the default key sequences
/// ([`crate::action::PREFIX_DEFAULTS`]).
pub const DEFAULT_PREFIX: &str = "ctrl+f";

section! {
    /// `[keys]`: the prefix key of key sequences (ADR 0029).
    pub struct KeysConfig {
        /// A key that starts key sequences, as in tmux and herdr: `prefix+a` in `[keybindings]` means this key, then `a`. pytty waits for the second key with no time limit; Esc cancels. The prefix key does not go to the program: `prefix+f` types it there. Empty: no prefix, the `prefix+` sequences are off, and the key goes to the program.
        prefix: String = DEFAULT_PREFIX.to_owned(), "Prefix key", OptionKind::Shortcut;
    }
}

section! {
    /// `[cluster]`: pyttys that show the same spaces and tabs (ADR 0041).
    pub struct ClusterConfig {
        /// Show the same machines, spaces and tabs as pytty on your other computers and your phone. They connect through Tailscale. Each one keeps its own tab on screen. A terminal that runs with no tab gets one, quitting pytty ends no program, and closing a tab ends its programs for all. Only the devices in `~/.config/tyttyy/devices` can connect to this computer: without that list, none. Needs `tyttyy` on each computer. How to set it up: docs/cluster.md.
        enabled: bool = false, "Share tabs between computers";
        /// The name of this computer on the others. Give each one its own name, and keep it: the terminals are known by it. Empty: the host name.
        name: String = String::new(), "Name of this computer";
        /// The Tailscale login of the only user who can connect. Empty: the login of this computer.
        owner: String = String::new(), "Owner";
        /// Tailscale names of your other computers. One is enough: pytty learns about all others from it.
        peers: Vec<String> = Vec::new(), "Connect with";
    }
}

section! {
    /// `[web]`: this pytty in a browser (ADR 0041).
    pub struct WebConfig {
        /// Show this pytty as a web page, for a phone or another computer. It answers only on this computer, at `127.0.0.1`; `tailscale serve` brings it to your other devices. Only your devices in the file `~/.config/tyttyy/devices` get in, because the page is a shell on this computer: docs/web.md.
        enabled: bool = false, "Web page";
        /// The port of the web page.
        port: u16 = 9090, "Port", int(1, 65_535);
        /// Ports for links to servers on this computer and on the other machines, such as `9001-9008`: a link to `http://127.0.0.1:3000` in a terminal then opens in the browser through one of them. `tailscale serve` must bring out each one with the same number. Empty: such links do not open.
        link_ports: String = String::new(), "Ports for links";
        /// The command of the New Agent button of the page, such as `claude`. It runs in your shell on the machine that the page shows. Empty: no button.
        agent: String = String::new(), "New Agent command";
    }
}

section! {
    /// `[agent_commands]`: what the button in the conversation of an agent sends.
    pub struct AgentCommandsConfig {
        /// The commands behind the `/` button of a conversation with Claude Code, in the order of the menu. An entry can be any text, also a message; a tap sends it at once. Empty: only the way to edit them.
        claude: Vec<String> = texts(&["/clear", "/resume", "/model", "/remote-control"]), "Commands for Claude Code";
        /// The same for Codex.
        codex: Vec<String> = texts(&["/clear", "/resume", "/model", "/status"]), "Commands for Codex";
        /// The same for Antigravity.
        antigravity: Vec<String> = texts(&["/clear", "/resume", "/model", "/usage"]), "Commands for Antigravity";
    }
}

fn texts(all: &[&str]) -> Vec<String> {
    all.iter().map(|&text| text.to_owned()).collect()
}

choice! {
    /// Which panes the agents list of a window shows.
    pub enum AgentsScope {
        Space => "space", "This space";
        All => "all", "All windows";
        Window => "window", "This window";
    }
}

choice! {
    /// The order of the rows of the agents list.
    pub enum AgentsSort {
        Spaces => "spaces", "Grouped";
        Priority => "priority", "Priority";
    }
}

impl AgentsSort {
    /// The text of the sort label in the heading of the agents list: the title of the value
    /// in lower case, as herdr writes it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Spaces => "grouped",
            Self::Priority => "priority",
        }
    }
}

choice! {
    /// When a window shows its sidebar by default.
    pub enum SidebarShow {
        Auto => "auto", "With multiple spaces";
        Always => "always", "Always";
    }
}

section! {
    /// `[sidebar]`: the sidebar of a window, with the spaces list and the agents list, which shows the agent panes.
    pub struct SidebarConfig {
        /// When a window shows its sidebar by default. `auto`: with two or more spaces; `always`: also with one space. Show Sidebar (`toggle_sidebar`) overrides one window, until this setting changes.
        show: SidebarShow = SidebarShow::Auto, "Show";
        /// Default width of the sidebar in logical pixels (points on macOS), 140 to 960. Dragging the edge changes one window, until this setting changes.
        width: u32 = crate::workspace::SIDEBAR_WIDTH, "Width", int(crate::workspace::SIDEBAR_WIDTH_MIN as i64, crate::workspace::SIDEBAR_WIDTH_MAX as i64);
        /// The agent panes of the `space` on screen, of `all` windows, or of the `window`. Next Agent and Previous Agent follow it. First Agent by Priority looks in all windows with `space` too.
        agents_scope: AgentsScope = AgentsScope::Space, "Agents of";
        /// `spaces` (Grouped): the order of the windows, spaces and tabs, with a heading row for each space. `priority` (Priority): needs you, failed, finished, working, idle, unknown, and in each of these the newest work first (to look at a result does not count). Sort Agents by Priority (`toggle_agents_sort`) changes the order of one window, until this setting changes.
        agents_sort: AgentsSort = AgentsSort::Spaces, "Order of agents";
        /// Foreground program names that make a pane an agent pane. A pane whose program reports its state (OSC 7501) or a status (OSC 21337) is an agent pane also without its name here. Names match exactly (on Windows, case and a final `.exe` are optional), and on macOS the name of the file that runs or the name that started the program (the `claude` of the installer runs a file `2.1.345`; the Homebrew cask of `agy` runs `antigravity`). Linux keeps only the first 15 characters of a program name, so a longer name never matches there. Empty: only the reports make agent panes.
        agent_programs: Vec<String> = default_agent_programs(), "Agent programs";
        /// In navigation mode (`navigate_sidebar`), show each space and agent pane while the selection moves; Esc goes back to the pane where the mode started. Off: the window changes only at Enter. An agent pane of another window shows only at Enter.
        navigation_follows: bool = false, "Show the selection while navigating";
    }
}

/// The foreground program names of the agents list by default.
pub fn default_agent_programs() -> Vec<String> {
    ["claude", "codex", "agy", "antigravity", "pi", "opencode"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// A pane's background image, resolved from the config.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundImage {
    pub path: PathBuf,
    /// How much it covers the background colour, 0.0 to 1.0.
    pub opacity: f32,
    pub fit: pytty_frame::ImageFit,
}

/// A named set of overrides for new sessions.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub command: Option<Vec<String>>,
    pub cwd: Option<String>,
    /// Added to (and overriding) the top-level `terminal.env`.
    pub env: BTreeMap<String, String>,
    /// Colour scheme in dark mode instead of `theme.dark`.
    pub dark_theme: Option<String>,
    /// Colour scheme in light mode instead of `theme.light`.
    pub light_theme: Option<String>,
    /// Layered over all other colours.
    pub colors: Option<ColorLayer>,
    pub font_family: Option<String>,
    /// Points at the default zoom; window zoom scales it.
    pub font_size: Option<f32>,
    /// Instead of the setting of `[font]` with the same name, as the fields up to
    /// `cell_width`.
    pub font_weight: Option<u16>,
    pub font_bold_weight: Option<u16>,
    pub font_features: Option<Vec<String>>,
    pub font_variations: Option<Vec<String>>,
    pub ligatures: Option<bool>,
    pub line_height: Option<f32>,
    pub cell_width: Option<f32>,
    /// Text drawn large and translucent in the pane's corner, e.g. `"PROD"`.
    pub badge: Option<String>,
    /// Background image instead of `background.image`.
    pub background_image: Option<String>,
    /// Instead of `background.opacity`, also for the general image.
    pub background_opacity: Option<f32>,
    /// Instead of `background.fit`, also for the general image.
    pub background_fit: Option<ImageFitName>,
    /// Instead of `terminal.cursor_style`, for new panes.
    pub cursor_style: Option<CursorStyleName>,
    /// Instead of `terminal.cursor_blink`, for new panes.
    pub cursor_blink: Option<bool>,
    /// Instead of `terminal.bold_is_bright`.
    pub bold_is_bright: Option<bool>,
    /// Timestamps instead of `terminal.timestamps`.
    pub timestamps: Option<bool>,
    /// Instead of `terminal.option_as_alt`, for new panes.
    pub option_as_alt: Option<OptionAsAltName>,
    /// Instead of `terminal.close_on_exit`.
    pub close_on_exit: Option<bool>,
    /// Switch panes to this profile automatically while one of these rules matches.
    pub when: Vec<ProfileRule>,
    /// Per-profile send-to-terminal keybindings and `unbind` entries (single chords only).
    #[serde(default)]
    pub keybindings: BTreeMap<String, String>,
}

impl Profile {
    /// Scheme names the profile refers to.
    fn scheme_names(&self) -> impl Iterator<Item = &str> {
        self.dark_theme
            .iter()
            .chain(&self.light_theme)
            .map(String::as_str)
    }
}

/// Where a config came from, for locating problems, and the colour schemes it names.
/// Not part of equality.
#[derive(Clone, Debug, Default)]
struct Source {
    path: Option<PathBuf>,
    text: Option<Arc<str>>,
    schemes: BTreeMap<String, Result<ColorScheme, String>>,
    /// The keys of `[keybindings]` in file order: `Config::keybindings` is sorted.
    keybinding_order: Vec<String>,
    /// The keys of each `[profiles.<name>.keybindings]` in file order.
    profile_keybinding_order: BTreeMap<String, Vec<String>>,
    /// Profile rules, compiled on first use.
    rules: OnceLock<Arc<auto::CompiledRules>>,
    /// Link rules, compiled on first use.
    links: OnceLock<link_rules::CompiledLinks>,
    /// The rules that select the program of a link, compiled on first use.
    open: OnceLock<link_open::CompiledOpen>,
    /// Triggers, compiled on first use.
    triggers: OnceLock<triggers::CompiledTriggers>,
    /// The entries that pytty skipped, in file order.
    problems: Vec<ConfigDiagnostic>,
    /// What a fix of each of `problems` removes from the file, in the same order.
    removals: Vec<problems::Removal>,
    /// The items that went from each list of tables: the path of the list and their
    /// indexes in the file.
    skipped_items: Vec<(Vec<String>, Vec<usize>)>,
}

/// The keys of the `[keybindings]` table of `text`, in file order.
fn keybinding_order(text: &str) -> Vec<String> {
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    doc.get("keybindings")
        .and_then(toml_edit::Item::as_table_like)
        .map(|table| table.iter().map(|(key, _)| key.to_owned()).collect())
        .unwrap_or_default()
}

/// The keys of each `[profiles.<name>.keybindings]` table of `text`, in file order.
fn profile_keybinding_order(text: &str) -> BTreeMap<String, Vec<String>> {
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return BTreeMap::new();
    };
    let Some(profiles) = doc.get("profiles").and_then(toml_edit::Item::as_table_like) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (name, item) in profiles.iter() {
        if let Some(kb) = item
            .as_table_like()
            .and_then(|t| t.get("keybindings"))
            .and_then(toml_edit::Item::as_table_like)
        {
            out.insert(
                name.to_owned(),
                kb.iter().map(|(key, _)| key.to_owned()).collect(),
            );
        }
    }
    out
}

impl Source {
    fn rules(&self, config: &Config) -> &auto::CompiledRules {
        self.rules
            .get_or_init(|| auto::CompiledRules::compile(config))
    }

    fn triggers(&self, config: &Config) -> &triggers::CompiledTriggers {
        self.triggers
            .get_or_init(|| triggers::CompiledTriggers::compile(config))
    }

    fn links(&self, config: &Config) -> &link_rules::CompiledLinks {
        self.links
            .get_or_init(|| link_rules::CompiledLinks::compile(config))
    }

    fn open(&self, config: &Config) -> &link_open::CompiledOpen {
        self.open
            .get_or_init(|| link_open::CompiledOpen::compile(config))
    }
}

impl PartialEq for Source {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file has a TOML syntax error; the location is in the diagnostic. Wrong keys and
    /// values are no error: pytty skips them ([`Config::load_problems`]).
    #[error("{0}")]
    Parse(ConfigDiagnostic),
    /// `set_config` was given an unknown key or a value the option does not allow.
    #[error("{key}: {message}")]
    Invalid { key: String, message: String },
    #[error("cannot write {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    /// There is no config file (the workspace was created from a `Config`).
    #[error("there is no config file")]
    NoFile,
    /// The fix of a config problem found the file changed: the entry at that place is not
    /// the faulty entry of the problem now. Nothing was written.
    #[error(
        "the configuration file changed after pytty showed this problem, so pytty did not change the file"
    )]
    Changed,
}

impl ConfigError {
    /// The error as a diagnostic, for the same banner as warnings.
    pub fn diagnostic(&self) -> ConfigDiagnostic {
        match self {
            Self::Parse(diagnostic) => diagnostic.clone(),
            Self::Read { path, source } | Self::Write { path, source } => {
                ConfigDiagnostic::new(source.to_string()).in_file(Some(path))
            }
            Self::Invalid { key, message } => ConfigDiagnostic {
                key: Some(key.clone()),
                ..ConfigDiagnostic::new(message.clone())
            },
            Self::NoFile | Self::Changed => ConfigDiagnostic::new(self.to_string()),
        }
    }
}

/// The light or dark system appearance. Frontends report it with
/// [`crate::Workspace::set_appearance`]; `theme.appearance` can override it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

const GENERAL: SectionInfo = SectionInfo {
    key: "",
    title: "General",
};

impl Config {
    /// The config file location: `$PYTTY_CONFIG` if set, else `pytty/config.toml` in the
    /// platform's config directory. Inside Flatpak, whose `XDG_CONFIG_HOME` is private to the
    /// app, the host's (`$HOST_XDG_CONFIG_HOME`, else `~/.config`) is used, so the file and
    /// the path that pytty shows are the same as a native install's.
    pub fn default_path() -> Option<PathBuf> {
        resolve_default_path(
            |key| std::env::var_os(key),
            Path::new("/.flatpak-info").exists(),
            || Some(etcetera::choose_base_strategy().ok()?.config_dir()),
            Path::is_dir,
        )
    }

    /// Where state belongs (session restore, recent searches; never in the config):
    /// `$XDG_STATE_HOME/pytty` (default `~/.local/state/pytty`) on macOS and Linux,
    /// `%LOCALAPPDATA%\pytty` on Windows.
    pub fn state_dir() -> Option<PathBuf> {
        let strategy = etcetera::choose_base_strategy().ok()?;
        let base = strategy.state_dir().unwrap_or_else(|| strategy.cache_dir());
        Some(base.join("pytty"))
    }

    /// The colour scheme directory for a config file: `themes/` next to it.
    pub fn themes_dir(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("themes")
    }

    /// Parse config text (scheme names resolve to built-in schemes only).
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        Self::parse(text, None)
    }

    /// Parse config text read from `path`; scheme names also resolve to files in its
    /// `themes/` directory. Only a TOML syntax error fails: pytty skips each other entry that
    /// it cannot use, and [`Config::load_problems`] says where and why (ADR 0004).
    pub fn parse(text: &str, path: Option<&Path>) -> Result<Self, ConfigError> {
        let (mut config, skips) =
            check::read(text).map_err(|problem| ConfigError::Parse(problem.in_file(path)))?;
        let mut problems: Vec<(ConfigDiagnostic, problems::Removal)> = skips
            .entries
            .into_iter()
            .map(|skipped| {
                let keys: Vec<&str> = skipped.keys.iter().map(String::as_str).collect();
                let problem =
                    ConfigDiagnostic::at_key(&skipped.message, Some(text), &keys).in_file(path);
                (problem, skipped.removal)
            })
            .collect();
        problems.sort_by_key(|(problem, _)| (problem.line, problem.column));
        let (problems, removals) = problems.into_iter().unzip();
        let themes_dir = path.map(Self::themes_dir);
        let mut schemes = BTreeMap::new();
        for name in config.scheme_names() {
            let scheme = schemes::find_scheme(name, themes_dir.as_deref());
            schemes.insert(name.to_owned(), scheme);
        }
        config.source = Source {
            path: path.map(Path::to_path_buf),
            text: Some(text.into()),
            schemes,
            keybinding_order: keybinding_order(text),
            profile_keybinding_order: profile_keybinding_order(text),
            rules: OnceLock::new(),
            links: OnceLock::new(),
            open: OnceLock::new(),
            triggers: OnceLock::new(),
            problems,
            removals,
            skipped_items: skips.items,
        };
        Ok(config)
    }

    /// The entries of the file that pytty skipped (unknown keys and sections, values of the
    /// wrong type or out of their range), in file order. [`Config::diagnostics`] has them
    /// first.
    pub fn load_problems(&self) -> &[ConfigDiagnostic] {
        &self.source.problems
    }

    /// `diagnostic` (one of [`Config::diagnostics`]) as the banner and the problem list of
    /// the settings window show it: with its fix when pytty skipped the entry, and the
    /// option that it is about.
    pub fn problem(&self, diagnostic: &ConfigDiagnostic) -> ConfigProblem {
        let fix = self
            .source
            .problems
            .iter()
            .position(|problem| problem == diagnostic)
            .map(|index| ProblemFix::new(self.source.removals[index].clone()))
            .or_else(|| {
                (self.prefix_problem().as_ref() == Some(diagnostic))
                    .then(ProblemFix::turn_prefix_off)
            });
        ConfigProblem {
            diagnostic: diagnostic.clone(),
            fix,
            option: diagnostic
                .key
                .as_deref()
                .and_then(|key| self.option_of(key)),
        }
    }

    /// The option at dotted `key` or the option that holds it (`terminal.env` for
    /// `terminal.env.A`), as its key.
    fn option_of(&self, key: &str) -> Option<String> {
        let keys = toml_edit::Key::parse(key).ok()?;
        let keys: Vec<&str> = keys.iter().map(toml_edit::Key::get).collect();
        (1..=keys.len())
            .rev()
            .map(|n| diagnostic::dotted_key(&keys[..n]))
            .find(|key| self.option(key).is_some())
    }

    /// Load a file; a missing file is the default config.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, Some(path)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Write the commented template to `path` unless a file exists there.
    pub fn create_if_missing(path: &Path) -> std::io::Result<()> {
        if path.exists() {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, TEMPLATE)
    }

    /// Every option with its default and current value, in file order. Settings UIs render
    /// from this; tables are listed too: `terminal.env` is an
    /// [`OptionKind::Environment`] with an editor, `palette_overrides` is edited in the file.
    /// Profiles and keybindings are not options.
    pub fn options(&self) -> Vec<ConfigOption> {
        let defaults = Self::default();
        let mut out = Vec::new();
        let Self {
            default_profile,
            font,
            window,
            terminal,
            theme,
            colors,
            dark_colors,
            light_colors,
            hotkey,
            notifications,
            clipboard,
            links,
            badge,
            background,
            restore,
            startup,
            shell_integration,
            images,
            keys,
            sidebar,
            cluster,
            web,
            agent_commands,
            profiles: _,
            keybindings: _,
            triggers: _,
            hosts: _,
            source: _,
        } = self;
        out.push(ConfigOption::new(
            GENERAL,
            "default_profile",
            "Default profile",
            &["Profile that new windows and tabs use. None: the general settings."],
            OptionKind::Profile,
            defaults.default_profile.to_value(),
            default_profile.to_value(),
        ));
        let section = |key, title| SectionInfo { key, title };
        font.collect_options(&defaults.font, section("font", "Font"), &mut out);
        window.collect_options(&defaults.window, section("window", "Window"), &mut out);
        terminal.collect_options(
            &defaults.terminal,
            section("terminal", "Terminal"),
            &mut out,
        );
        theme.collect_options(&defaults.theme, section("theme", "Theme"), &mut out);
        colors.collect_options(&defaults.colors, section("colors", "Colors"), &mut out);
        dark_colors.collect_options(
            &defaults.dark_colors,
            section("dark_colors", "Dark Colors"),
            &mut out,
        );
        light_colors.collect_options(
            &defaults.light_colors,
            section("light_colors", "Light Colors"),
            &mut out,
        );
        hotkey.collect_options(
            &defaults.hotkey,
            section("hotkey", "Hotkey Window"),
            &mut out,
        );
        // The defaults of the height and the width follow the position.
        let (height, width) = hotkey.position.default_size();
        for option in &mut out {
            match option.key.as_str() {
                "hotkey.height" => option.default = height.to_value(),
                "hotkey.width" => option.default = width.to_value(),
                _ => {}
            }
        }
        notifications.collect_options(
            &defaults.notifications,
            section("notifications", "Notifications"),
            &mut out,
        );
        clipboard.collect_options(
            &defaults.clipboard,
            section("clipboard", "Clipboard"),
            &mut out,
        );
        links.collect_options(&defaults.links, section("links", "Links"), &mut out);
        badge.collect_options(&defaults.badge, section("badge", "Badge"), &mut out);
        background.collect_options(
            &defaults.background,
            section("background", "Background Image"),
            &mut out,
        );
        startup.collect_options(&defaults.startup, section("startup", "Startup"), &mut out);
        restore.collect_options(
            &defaults.restore,
            section("restore", "Session Restore"),
            &mut out,
        );
        shell_integration.collect_options(
            &defaults.shell_integration,
            section("shell_integration", "Shell Integration"),
            &mut out,
        );
        images.collect_options(&defaults.images, section("images", "Images"), &mut out);
        keys.collect_options(&defaults.keys, section("keys", "Keys"), &mut out);
        sidebar.collect_options(&defaults.sidebar, section("sidebar", "Sidebar"), &mut out);
        cluster.collect_options(
            &defaults.cluster,
            section("cluster", "Shared Tabs"),
            &mut out,
        );
        web.collect_options(&defaults.web, section("web", "Web Page"), &mut out);
        agent_commands.collect_options(
            &defaults.agent_commands,
            section("agent_commands", "Agent Commands"),
            &mut out,
        );
        out
    }

    /// The schema: every option with its default as both default and value.
    pub fn schema() -> Vec<ConfigOption> {
        Self::default().options()
    }

    /// One option by dotted key, also a field of a profile (`profiles.<name>.<field>`, see
    /// [`Config::profile_options`]).
    pub fn option(&self, key: &str) -> Option<ConfigOption> {
        if let Some((profile, field)) = profiles::split_profile_key(key) {
            return self.profile_option(&profile, &field);
        }
        self.options().into_iter().find(|o| o.key == key)
    }

    /// True when the config file sets the option at dotted `key`, also to its default value
    /// or to a value that pytty skips ([`Config::load_problems`]). [`Config::options`] gives
    /// the value in effect, which is the default for the last two.
    pub fn is_set(&self, key: &str) -> bool {
        let Some(doc) = self
            .source
            .text
            .as_deref()
            .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
        else {
            return false;
        };
        let Ok(keys) = toml_edit::Key::parse(key) else {
            return false;
        };
        let mut item = doc.as_item();
        for name in keys.iter().map(toml_edit::Key::get) {
            match item.get(name) {
                Some(next) => item = next,
                None => return false,
            }
        }
        true
    }

    /// The renderer's font settings at `points` (a window's current size; use
    /// `self.font.size` for new windows).
    pub fn font_config(&self, points: f32) -> pytty_text::FontConfig {
        self.profile_font_config(None, points)
    }

    /// The font for a pane using `profile` (its font fields, with `font_size` scaled by the
    /// window's zoom) at the window's `points`.
    pub fn profile_font_config(
        &self,
        profile: Option<&str>,
        points: f32,
    ) -> pytty_text::FontConfig {
        let font = &self.font;
        let profile = profile.and_then(|name| self.profile(Some(name)));
        let points = match profile.and_then(|p| p.font_size) {
            Some(size) if font.size > 0.0 => size * points / font.size,
            _ => points,
        };
        let family = profile
            .and_then(|p| p.font_family.as_ref())
            .or(font.family.as_ref());
        let mut families: Vec<String> = family.into_iter().cloned().collect();
        if families.is_empty() && !font.fallback.is_empty() {
            // Keep the platform's monospace font first when only fallbacks are set.
            families = match pytty_text::DEFAULT_FAMILIES {
                [] => vec!["monospace".to_owned()],
                defaults => defaults.iter().map(|f| (*f).to_owned()).collect(),
            };
        }
        families.extend(font.fallback.iter().cloned());
        let ligatures = profile.and_then(|p| p.ligatures).unwrap_or(font.ligatures);
        let mut features: Vec<String> = if ligatures {
            Vec::new()
        } else {
            vec!["-calt".into(), "-liga".into()]
        };
        let own_features = profile.and_then(|p| p.font_features.as_ref());
        features.extend(own_features.unwrap_or(&font.features).iter().cloned());
        let weight = profile.and_then(|p| p.font_weight).unwrap_or(font.weight);
        let bold_weight = profile
            .and_then(|p| p.font_bold_weight)
            .unwrap_or(font.bold_weight);
        pytty_text::FontConfig {
            families,
            size: points,
            weight: f32::from(weight),
            bold_weight: f32::from(bold_weight),
            features,
            font_files: font.files.iter().map(|f| expand_home(f)).collect(),
            line_height: profile
                .and_then(|p| p.line_height)
                .unwrap_or(font.line_height),
            cell_width: profile
                .and_then(|p| p.cell_width)
                .unwrap_or(font.cell_width),
            builtin_sprites: font.builtin_box_drawing,
            thicken: font.thicken,
            bold_family: font.bold_family.clone(),
            italic_family: font.italic_family.clone(),
            bold_italic_family: font.bold_italic_family.clone(),
            variations: profile
                .and_then(|p| p.font_variations.as_ref())
                .unwrap_or(&font.variations)
                .clone(),
        }
    }

    pub fn profile(&self, name: Option<&str>) -> Option<&Profile> {
        self.profile_entry(name).map(|(_, p)| p)
    }

    fn profile_entry(&self, name: Option<&str>) -> Option<(&str, &Profile)> {
        let name = name.or(self.default_profile.as_deref())?;
        self.profiles
            .get_key_value(name)
            .filter(|(k, _)| !profiles::is_reserved(k))
            .map(|(k, p)| (k.as_str(), p))
    }

    /// The appearance in effect: the system's, unless `theme.appearance` forces one.
    pub fn appearance(&self, system: Appearance) -> Appearance {
        match self.theme.appearance {
            AppearanceMode::System => system,
            AppearanceMode::Dark => Appearance::Dark,
            AppearanceMode::Light => Appearance::Light,
        }
    }

    /// The theme for the system appearance and a profile: the scheme for the effective
    /// appearance, then `[colors]`, `[dark_colors]` or `[light_colors]`, then the profile's
    /// colours. Problems are reported and skipped.
    pub fn theme(
        &self,
        system: Appearance,
        profile: Option<&str>,
    ) -> (Theme, Vec<ConfigDiagnostic>) {
        self.appearance_theme(self.appearance(system), profile)
    }

    /// The theme for one appearance whatever `theme.appearance` says, for example to
    /// preview the dark and the light scheme side by side.
    pub fn appearance_theme(
        &self,
        appearance: Appearance,
        profile: Option<&str>,
    ) -> (Theme, Vec<ConfigDiagnostic>) {
        self.resolve_appearance_theme(appearance, profile, None)
    }

    /// The theme for a settings preview: like [`Config::appearance_theme`], but substituting
    /// `scheme_override` (looked up in built-ins and `themes_dir`) for the configured scheme
    /// name when present, so a picker can preview another scheme with the active `[colors]`
    /// overrides, `minimum_contrast` and `bold_is_bright` before committing it.
    pub fn preview_theme(
        &self,
        appearance: Appearance,
        profile: Option<&str>,
        scheme_override: Option<&str>,
        themes_dir: Option<&Path>,
    ) -> Theme {
        self.resolve_appearance_theme(
            appearance,
            profile,
            scheme_override.map(|name| (name, themes_dir)),
        )
        .0
    }

    fn resolve_appearance_theme(
        &self,
        appearance: Appearance,
        profile: Option<&str>,
        scheme_override: Option<(&str, Option<&Path>)>,
    ) -> (Theme, Vec<ConfigDiagnostic>) {
        let profile = self.profile_entry(profile);
        let mut problems = Vec::new();
        let mut theme = Theme {
            cursor: None,
            cursor_text: None,
            selection_foreground: None,
            bold_is_bright: profile
                .and_then(|(_, p)| p.bold_is_bright)
                .unwrap_or(self.terminal.bold_is_bright),
            minimum_contrast: self.terminal.minimum_contrast.max(1.0),
            background_opacity: self.window.opacity.clamp(0.0, 1.0),
            badge_alpha: self.badge.opacity.clamp(0.0, 1.0),
            badge_position: match self.badge.position {
                BadgeCorner::TopRight => pytty_frame::BadgePosition::TopRight,
                BadgeCorner::TopLeft => pytty_frame::BadgePosition::TopLeft,
                BadgeCorner::BottomRight => pytty_frame::BadgePosition::BottomRight,
                BadgeCorner::BottomLeft => pytty_frame::BadgePosition::BottomLeft,
            },
            ..Theme::default()
        };

        let (scheme, profile_field, fallback) = match appearance {
            Appearance::Dark => (("dark", &self.theme.dark), "dark_theme", "pytty-dark"),
            Appearance::Light => (("light", &self.theme.light), "light_theme", "pytty-light"),
        };
        let profile_scheme = profile.and_then(|(name, p)| {
            let chosen = match appearance {
                Appearance::Dark => p.dark_theme.as_deref(),
                Appearance::Light => p.light_theme.as_deref(),
            };
            Some((chosen?, vec!["profiles", name, profile_field]))
        });
        let (name, keys, loaded) = match scheme_override {
            Some((override_name, themes_dir)) => {
                let loaded = self
                    .source
                    .schemes
                    .get(override_name)
                    .cloned()
                    .unwrap_or_else(|| schemes::find_scheme(override_name, themes_dir));
                (override_name, vec!["theme", scheme.0], loaded)
            }
            None => {
                let (name, keys) =
                    profile_scheme.unwrap_or((scheme.1.as_str(), vec!["theme", scheme.0]));
                let loaded = self.scheme(name);
                (name, keys, loaded)
            }
        };
        let scheme = match loaded {
            Ok(scheme) => scheme,
            Err(message) => {
                problems.push(self.diagnostic(&keys, message));
                builtin_scheme(fallback).cloned().unwrap_or_default()
            }
        };
        let mut warnings = Vec::new();
        scheme.variant(appearance).apply(&mut theme, &mut warnings);
        for (field, message) in warnings.drain(..) {
            problems.push(ConfigDiagnostic::new(format!(
                "colour scheme `{name}`: {field}: {message}"
            )));
        }

        let mode_colors = match appearance {
            Appearance::Dark => ("dark_colors", &self.dark_colors),
            Appearance::Light => ("light_colors", &self.light_colors),
        };
        let profile_colors = profile.and_then(|(name, p)| Some((name, p.colors.as_ref()?)));
        let layers = [
            (vec!["colors"], &self.colors),
            (vec![mode_colors.0], mode_colors.1),
        ]
        .into_iter()
        .chain(profile_colors.map(|(name, colors)| (vec!["profiles", name, "colors"], colors)));
        for (keys, layer) in layers {
            layer.apply(&mut theme, &mut warnings);
            for (field, message) in warnings.drain(..) {
                let mut path = keys.clone();
                path.push(&field);
                problems.push(self.diagnostic(&path, message));
            }
        }
        // A colour alone does not turn the cursor guide on.
        theme.cursor_guide = self
            .terminal
            .cursor_guide
            .then(|| theme.cursor_guide.unwrap_or(crate::theme::CURSOR_GUIDE));
        (theme, problems)
    }

    /// The colour scheme `name` resolves to.
    fn scheme(&self, name: &str) -> Result<ColorScheme, String> {
        match self.source.schemes.get(name) {
            Some(result) => result.clone(),
            None => schemes::find_scheme(name, None),
        }
    }

    /// Scheme names the config refers to.
    pub(crate) fn scheme_names(&self) -> impl Iterator<Item = &str> {
        [self.theme.dark.as_str(), self.theme.light.as_str()]
            .into_iter()
            .chain(self.profiles.values().flat_map(Profile::scheme_names))
    }

    /// Whether the config names colour scheme `name`: `theme.dark`, `theme.light`, or the
    /// `dark_theme` / `light_theme` of a profile. The config reads these schemes when it
    /// loads, so after a change to such a scheme call `Workspace::reload_config`.
    pub fn uses_scheme(&self, name: &str) -> bool {
        self.scheme_names().any(|used| used == name)
    }

    /// The names of the profiles whose `dark_theme` or `light_theme` is colour scheme
    /// `name`, in the order of `profiles`.
    pub fn profiles_using_scheme(&self, name: &str) -> Vec<&str> {
        self.profiles
            .iter()
            .filter(|(_, profile)| profile.scheme_names().any(|used| used == name))
            .map(|(profile_name, _)| profile_name.as_str())
            .collect()
    }

    /// Shortcuts: platform defaults plus the `[keybindings]` table, applied in file order,
    /// so the last entry of an action is the shortcut that menus show, and the prefix of
    /// `[keys]`. Invalid entries are reported and skipped. A chord that starts a key
    /// sequence is not a shortcut alone (ADR 0029): a default chord gives way to the
    /// sequence; an entry of the file wins over a sequence that starts with its chord, and
    /// the sequence is off and reported. A prefix chord that an entry binds is the shortcut
    /// of the entry, and the prefix is off ([`Config::prefix_conflict`]).
    pub fn keybindings(&self, platform: Platform) -> (KeyBindings, Vec<ConfigDiagnostic>) {
        let mut bindings = KeyBindings::defaults(platform);
        if self.window.tab_order == TabOrder::Attention {
            use crate::action::Action::SelectTab;
            for chord in bindings.chords_for(SelectTab(0)) {
                bindings.bind(chord, SelectTab(9));
            }
        }
        let mut problems = Vec::new();
        for (chord, action) in self.keybinding_entries() {
            for message in bindings.apply([(chord, action)]) {
                problems.push(self.diagnostic(&["keybindings", chord], message));
            }
        }
        let prefix = match self.keys.prefix.trim() {
            "" => None,
            text => match text.parse::<KeyChord>() {
                Ok(chord) => Some(chord),
                Err(err) => {
                    problems.push(self.diagnostic(&["keys", "prefix"], err.to_string()));
                    None
                }
            },
        };
        let conflict = self.prefix_conflict();
        if let Some(diagnostic) = self.prefix_problem() {
            problems.push(diagnostic);
        }
        bindings.set_prefix(prefix.filter(|_| conflict.is_none()));
        let direct = self.direct_entries();
        let sequences: Vec<(KeySequence, Binding)> = bindings
            .all_sequences()
            .map(|(seq, b)| (seq, b.clone()))
            .collect();
        for (sequence, binding) in sequences {
            let Some((first, _)) = sequence.chords(bindings.prefix()) else {
                continue;
            };
            let Some((_, _, owner)) = direct.iter().find(|(chord, ..)| *chord == first) else {
                continue;
            };
            bindings.bind_sequence(sequence, Action::Unbind);
            // A default sequence gives way silently, as a default chord does.
            if let Some(key) = self.sequence_entry(sequence) {
                problems.push(self.diagnostic(
                    &["keybindings", key],
                    format!(
                        "`{first}` is the shortcut of `{owner}`, so the key sequence `{sequence}` of `{binding}` is off: a key that starts a key sequence cannot be a shortcut alone"
                    ),
                ));
            }
        }
        bindings.unbind_sequence_starts();
        (bindings, problems)
    }

    /// Per-profile send-to-terminal keybindings (`[profiles.<name>.keybindings]`) and any
    /// invalid entries reported as diagnostics. Per-profile tables accept only single chords
    /// and only `send_escape:`, `send_text:`, `send_hex:` (with optional `primary:`) or
    /// `unbind`.
    pub fn profile_send_bindings(
        &self,
    ) -> (BTreeMap<String, ProfileSendBindings>, Vec<ConfigDiagnostic>) {
        let mut tables = BTreeMap::new();
        let mut problems = Vec::new();
        for name in self.profiles.keys().filter(|n| !profiles::is_reserved(n)) {
            let mut parsed = ProfileSendBindings::default();
            for (key, value) in self.profile_keybinding_entries(name) {
                let chord = match key.parse::<Shortcut>() {
                    Ok(Shortcut::Chord(chord)) => chord,
                    Ok(Shortcut::Sequence(_)) => {
                        problems.push(self.diagnostic(
                            &["profiles", name, "keybindings", key],
                            format!(
                                "`{key}`: per-profile keybindings support single shortcuts only, not key sequences"
                            ),
                        ));
                        continue;
                    }
                    Err(err) => {
                        problems.push(
                            self.diagnostic(
                                &["profiles", name, "keybindings", key],
                                err.to_string(),
                            ),
                        );
                        continue;
                    }
                };
                match value.parse::<Binding>() {
                    Ok(Binding::Send(send)) => parsed.bind(chord, Some(send)),
                    Ok(Binding::Action(Action::Unbind)) => parsed.bind(chord, None),
                    Ok(Binding::Action(_)) => {
                        problems.push(self.diagnostic(
                            &["profiles", name, "keybindings", key],
                            format!(
                                "`{value}`: per-profile keybindings support only `send_escape:`, `send_text:`, `send_hex:` and `unbind`"
                            ),
                        ));
                    }
                    Err(err) => {
                        problems.push(
                            self.diagnostic(
                                &["profiles", name, "keybindings", key],
                                err.to_string(),
                            ),
                        );
                    }
                }
            }
            if !parsed.is_empty() {
                tables.insert(name.clone(), parsed);
            }
        }
        (tables, problems)
    }

    /// `[profiles.<name>.keybindings]` in file order; entries not in source order follow in
    /// key order.
    pub(crate) fn profile_keybinding_entries(&self, name: &str) -> Vec<(&str, &str)> {
        let Some(profile) = self.profiles.get(name) else {
            return Vec::new();
        };
        let mut entries: Vec<(&str, &str)> = self
            .source
            .profile_keybinding_order
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|key| profile.keybindings.get_key_value(key))
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        for (key, value) in &profile.keybindings {
            if !entries.iter().any(|(k, _)| k == key) {
                entries.push((key, value));
            }
        }
        entries
    }

    /// The chords that the entries of `[keybindings]` bind to an action or send binding, with
    /// the key of the entry and the binding, after the entries that unbind them.
    fn direct_entries(&self) -> Vec<(KeyChord, &str, Binding)> {
        let mut direct: Vec<(KeyChord, &str, Binding)> = Vec::new();
        for (key, value) in self.keybinding_entries() {
            let (Ok(chord), Ok(binding)) = (key.parse::<KeyChord>(), value.parse::<Binding>())
            else {
                continue;
            };
            direct.retain(|(c, ..)| *c != chord);
            if !binding.is_unbind() {
                direct.push((chord, key, binding));
            }
        }
        direct
    }

    /// The key of the `[keybindings]` entry that binds `sequence` to a binding, if any.
    fn sequence_entry(&self, sequence: KeySequence) -> Option<&str> {
        self.keybinding_entries()
            .into_iter()
            .filter(|(key, value)| {
                key.parse::<KeySequence>().ok() == Some(sequence)
                    && value.parse::<Binding>().is_ok_and(|b| !b.is_unbind())
            })
            .map(|(key, _)| key)
            .next_back()
    }

    /// The problem when an entry of `[keybindings]` binds the chord of `[keys] prefix`:
    /// the entry applies and the prefix is off. Its fix turns the prefix off in the file
    /// ([`ProblemFix`] "Turn the Prefix Off"), which ends the problem.
    pub(crate) fn prefix_conflict(&self) -> Option<ConfigDiagnostic> {
        let prefix = self.keys.prefix.trim().parse::<KeyChord>().ok()?;
        let (chord, key, binding) = self
            .direct_entries()
            .into_iter()
            .find(|(chord, ..)| *chord == prefix)?;
        Some(self.diagnostic(
            &["keybindings", key],
            format!(
                "`{chord}` is the prefix key and the shortcut of `{binding}`: the shortcut applies, and the prefix and its key sequences are off"
            ),
        ))
    }

    /// The problem of the prefix chord whose fix turns the prefix off: a shortcut on the
    /// chord ([`Config::prefix_conflict`]), or an `unbind` entry on the chord that takes back
    /// no entry of the file. `unbind` does not turn the prefix off, so the key stays the
    /// prefix, and the problem tells the user to write `prefix = ""`.
    pub(crate) fn prefix_problem(&self) -> Option<ConfigDiagnostic> {
        if let Some(conflict) = self.prefix_conflict() {
            return Some(conflict);
        }
        let prefix = self.keys.prefix.trim().parse::<KeyChord>().ok()?;
        let mut bound = false;
        let mut unbind = None;
        for (key, value) in self.keybinding_entries() {
            if key.parse::<KeyChord>().ok() != Some(prefix) {
                continue;
            }
            match value.parse::<Binding>() {
                Ok(b) if b.is_unbind() && !bound => unbind = Some(key),
                Ok(b) => bound = !b.is_unbind(),
                Err(_) => {}
            }
        }
        let key = unbind?;
        Some(self.diagnostic(
            &["keybindings", key],
            format!(
                "`{prefix}` is the prefix key, and `unbind` does not turn it off: write `prefix = \"\"` in [keys] to give the key to the program"
            ),
        ))
    }

    /// `[keybindings]` in file order; entries that the file does not have (a config built
    /// in code) follow in key order.
    fn keybinding_entries(&self) -> Vec<(&str, &str)> {
        let mut entries: Vec<(&str, &str)> = self
            .source
            .keybinding_order
            .iter()
            .filter_map(|key| self.keybindings.get_key_value(key))
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        for (key, value) in &self.keybindings {
            if !entries.iter().any(|(k, _)| k == key) {
                entries.push((key, value));
            }
        }
        entries
    }

    /// Everything wrong with this config that did not stop it from loading: first the
    /// entries that pytty skipped ([`Config::load_problems`]), then unknown shortcuts and
    /// actions, invalid colours, missing schemes and profiles, secrets.
    pub fn diagnostics(&self, platform: Platform) -> Vec<ConfigDiagnostic> {
        let mut out = self.source.problems.clone();
        out.extend(self.keybindings(platform).1);
        out.extend(self.profile_send_bindings().1);
        out.extend(self.rule_diagnostics());
        out.extend(self.link_diagnostics());
        out.extend(self.link_open_diagnostics());
        out.extend(self.trigger_diagnostics());
        for (index, feature) in self.shell_integration.features.iter().enumerate() {
            if !crate::shell_integration::FEATURES.contains(&feature.as_str()) {
                out.push(self.diagnostic(
                    &["shell_integration", "features", &index.to_string()],
                    format!(
                        "unknown feature `{feature}`; use {}",
                        crate::shell_integration::FEATURES.join(", ")
                    ),
                ));
            }
        }
        for profile in self.profile_names() {
            for appearance in [Appearance::Dark, Appearance::Light] {
                out.extend(self.appearance_theme(appearance, Some(profile)).1);
            }
        }
        for name in self.profiles.keys().filter(|n| profiles::is_reserved(n)) {
            out.push(self.diagnostic(
                &["profiles", name],
                format!(
                    "`{name}` is the built-in profile, and pytty does not use this table: rename the profile"
                ),
            ));
        }
        for (key, name) in [
            ("default_profile", &self.default_profile),
            ("profile", &self.hotkey.profile),
        ] {
            if let Some(name) = name.as_deref().filter(|n| !self.has_profile(n)) {
                let keys: &[&str] = if key == "profile" {
                    &["hotkey", key]
                } else {
                    &[key]
                };
                out.push(self.diagnostic(
                    keys,
                    format!(
                        "no profile named `{name}`: create it on the Profiles page of the settings, or select another profile"
                    ),
                ));
            }
        }
        let shortcut = &self.hotkey.shortcut;
        if !shortcut.is_empty() && shortcut.parse::<KeyChord>().is_err() {
            out.push(self.diagnostic(
                &["hotkey", "shortcut"],
                format!("invalid shortcut `{shortcut}`"),
            ));
        }
        let envs = std::iter::once((vec!["terminal", "env"], &self.terminal.env)).chain(
            self.profiles
                .iter()
                .map(|(name, p)| (vec!["profiles", name.as_str(), "env"], &p.env)),
        );
        for (keys, env) in envs {
            for name in env.keys().filter(|name| looks_secret(name)) {
                let mut path = keys.clone();
                path.push(name);
                out.push(self.diagnostic(
                    &path,
                    format!("`{name}` looks like a secret; keep secrets out of the config (set it in your shell profile or a keychain)"),
                ));
            }
        }
        let mut unique = Vec::with_capacity(out.len());
        for diagnostic in out {
            if !unique.contains(&diagnostic) {
                unique.push(diagnostic);
            }
        }
        unique
    }

    /// A problem with the entry at `keys`, located in the source text when there is one.
    fn diagnostic(&self, keys: &[&str], message: impl Into<String>) -> ConfigDiagnostic {
        let keys = self.file_keys(keys);
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        ConfigDiagnostic::at_key(message, self.source.text.as_deref(), &keys)
            .in_file(self.source.path.as_deref())
    }

    /// `keys` of this config as keys of its file: an index into a list of tables counts the
    /// items that pytty skipped there too.
    fn file_keys(&self, keys: &[&str]) -> Vec<String> {
        let mut keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        for (list, skipped) in &self.source.skipped_items {
            let n = list.len();
            if keys.len() > n
                && keys[..n] == list[..]
                && let Ok(mut index) = keys[n].parse::<usize>()
            {
                for skipped in skipped {
                    if *skipped <= index {
                        index += 1;
                    }
                }
                keys[n] = index.to_string();
            }
        }
        keys
    }

    /// Everything a new session needs, for `profile` (or the default profile) at `size`.
    pub fn session_config(
        &self,
        profile: Option<&str>,
        appearance: Appearance,
        size: GridSize,
    ) -> SessionConfig {
        let terminal = &self.terminal;
        let chosen = self.profile(profile);
        let mut env: BTreeMap<String, String> = terminal.env.clone();
        if let Some(p) = chosen {
            env.extend(p.env.clone());
        }
        let cwd = chosen
            .and_then(|p| p.cwd.as_deref())
            .or(terminal.cwd.as_deref())
            .map(expand_home);
        SessionConfig {
            command: chosen
                .and_then(|p| p.command.clone())
                .unwrap_or_else(|| terminal.command.clone()),
            cwd,
            env: env.into_iter().collect(),
            env_remove: Vec::new(),
            size,
            theme: self.theme(appearance, profile).0,
            scrollback_bytes: Some(
                usize::try_from(terminal.scrollback_mb).unwrap_or(usize::MAX) << 20,
            ),
            cursor_style: match chosen
                .and_then(|p| p.cursor_style)
                .unwrap_or(terminal.cursor_style)
            {
                CursorStyleName::Block => CursorStyle::Block,
                CursorStyleName::Bar => CursorStyle::Bar,
                CursorStyleName::Underline => CursorStyle::Underline,
            },
            cursor_blink: chosen
                .and_then(|p| p.cursor_blink)
                .unwrap_or(terminal.cursor_blink),
            option_as_alt: match chosen
                .and_then(|p| p.option_as_alt)
                .unwrap_or(terminal.option_as_alt)
            {
                OptionAsAltName::None => OptionAsAlt::None,
                OptionAsAltName::Left => OptionAsAlt::Left,
                OptionAsAltName::Right => OptionAsAlt::Right,
                OptionAsAltName::Both => OptionAsAlt::Both,
            },
            double_click: Duration::from_millis(u64::from(terminal.double_click_ms)),
            grapheme_clustering: terminal.grapheme_clustering,
            link_rules: self.link_rules(),
            notify_long_commands: self.long_command_threshold(),
            notify_agent_finished: self.notifications.agent_finished,
            notify_only_unfocused: self.notifications.only_when_unfocused,
            clipboard_read: self.clipboard.osc52_read,
            clipboard_write: self.clipboard.osc52_write,
            image_memory: self.image_memory(),
            // The workspace decides where the program runs.
            daemon: None,
            daemon_tag: 0,
            tyttyy: None,
            tyttyy_session: None,
            tyttyy_viewer: false,
            predictive_echo_ms: 50,
            reported_title: None,
            downloads: self.images.downloads,
            visual_bell: matches!(self.notifications.bell, BellStyle::Visual | BellStyle::Both),
            timestamps: self.timestamps(profile),
            timestamp_repeat_mark: terminal.timestamp_repeat_mark,
            triggers: Arc::from(self.triggers_for(profile)),
        }
    }

    /// Whether panes using `profile` show timestamps: its `timestamps`, else
    /// `terminal.timestamps`.
    pub fn timestamps(&self, profile: Option<&str>) -> bool {
        self.profile(profile)
            .and_then(|p| p.timestamps)
            .unwrap_or(self.terminal.timestamps)
    }

    /// Whether a pane using `profile` closes when its program ends: its `close_on_exit`, else
    /// `terminal.close_on_exit`.
    pub fn close_on_exit(&self, profile: Option<&str>) -> bool {
        self.profile(profile)
            .and_then(|p| p.close_on_exit)
            .unwrap_or(self.terminal.close_on_exit)
    }

    /// The inline image budget per screen in bytes (`[images] memory_limit_mb`; 0 is off).
    pub fn image_memory(&self) -> u64 {
        u64::from(self.images.memory_limit_mb) << 20
    }

    /// The background image for a pane using `profile` (its `background_image`, else
    /// `background.image`, and the same for the opacity and the fit), with `~` expanded;
    /// `None` without one.
    pub fn background_image(&self, profile: Option<&str>) -> Option<BackgroundImage> {
        let profile = self.profile(profile);
        let path = profile
            .and_then(|p| p.background_image.as_deref())
            .or(self.background.image.as_deref())
            .filter(|p| !p.trim().is_empty())?;
        Some(BackgroundImage {
            path: expand_home(path),
            opacity: profile
                .and_then(|p| p.background_opacity)
                .unwrap_or(self.background.opacity)
                .clamp(0.0, 1.0),
            fit: match profile
                .and_then(|p| p.background_fit)
                .unwrap_or(self.background.fit)
            {
                ImageFitName::Cover => pytty_frame::ImageFit::Cover,
                ImageFitName::Contain => pytty_frame::ImageFit::Contain,
                ImageFitName::Stretch => pytty_frame::ImageFit::Stretch,
                ImageFitName::Tile => pytty_frame::ImageFit::Tile,
            },
        })
    }

    /// How long a command must run before its end is notified (`None`: never).
    pub fn long_command_threshold(&self) -> Option<Duration> {
        let seconds = self.notifications.long_command_seconds;
        (seconds > 0).then(|| Duration::from_secs(u64::from(seconds)))
    }
}

fn resolve_default_path(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    in_flatpak: bool,
    config_dir: impl FnOnce() -> Option<PathBuf>,
    is_dir: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let set = |key: &str| {
        env(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = set("PYTTY_CONFIG") {
        return Some(path);
    }
    // Flatpak sets HOST_XDG_CONFIG_HOME when the host sets XDG_CONFIG_HOME, and resolves
    // `--filesystem=xdg-config/pytty` the same way (else `~/.config`). It mounts that
    // directory at its host path and also in the private XDG_CONFIG_HOME; the private path
    // does not exist on the host. Without the permission the private directory is the
    // app's own, at the same path on the host.
    let host = in_flatpak
        .then(|| set("HOST_XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config"))))
        .flatten()
        .filter(|dir| is_dir(&dir.join("pytty")));
    let dir = host.or_else(config_dir)?;
    Some(dir.join("pytty").join("config.toml"))
}

/// Environment variable names that usually hold credentials.
fn looks_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
        "CREDENTIAL",
    ]
    .iter()
    .any(|word| upper.contains(word))
}

impl ColorLayer {
    /// Apply the colours set in this layer to `theme`; invalid ones are reported as
    /// `(field, message)` and skipped.
    pub(crate) fn apply(&self, theme: &mut Theme, warnings: &mut Vec<(String, String)>) {
        let mut parse = |name: &str, value: Option<&str>| -> Option<Rgb> {
            let value = value?;
            let color = pytty_vt::parse_color(value);
            if color.is_none() {
                warnings.push((name.to_owned(), format!("invalid colour `{value}`")));
            }
            color
        };
        if let Some(c) = parse("foreground", self.foreground.as_deref()) {
            theme.foreground = c;
        }
        if let Some(c) = parse("background", self.background.as_deref()) {
            theme.background = c;
        }
        if let Some(c) = parse("cursor", self.cursor.as_deref()) {
            theme.cursor = Some(c);
        }
        if let Some(c) = parse("cursor_text", self.cursor_text.as_deref()) {
            theme.cursor_text = Some(c);
        }
        if let Some(c) = parse("selection_foreground", self.selection_foreground.as_deref()) {
            theme.selection_foreground = Some(c);
        }
        if let Some(c) = parse("selection_background", self.selection_background.as_deref()) {
            theme.selection_background = Some(c);
        }
        if let Some(c) = parse("search_match", self.search_match.as_deref()) {
            theme.search_match = c;
        }
        if let Some(c) = parse("search_match_active", self.search_match_active.as_deref()) {
            theme.search_match_active = c;
        }
        if let Some(c) = parse("badge", self.badge.as_deref()) {
            theme.badge_color = Some(c);
        }
        if let Some(c) = parse("cursor_guide", self.cursor_guide.as_deref()) {
            theme.cursor_guide = Some(c);
        }
        for (index, value) in self.palette.iter().take(16).enumerate() {
            if let Some(c) = parse("palette", Some(value)) {
                theme.palette[index] = c;
            }
        }
        for (index, value) in &self.palette_overrides {
            if let Some(c) = parse("palette_overrides", Some(value)) {
                theme.palette[usize::from(*index)] = c;
            }
        }
    }

    /// The layer as TOML (a scheme file).
    pub fn to_toml(&self) -> String {
        let mut doc = toml_edit::DocumentMut::new();
        let mut fields = Vec::new();
        self.collect_options(
            &Self::default(),
            SectionInfo { key: "", title: "" },
            &mut fields,
        );
        for option in fields {
            let field = option.key.as_str();
            match option.value {
                ConfigValue::Table(pairs) if pairs.is_empty() => {}
                ConfigValue::List(items) if items.is_empty() => {}
                value => {
                    if let Some(v) = value.to_toml() {
                        doc[field] = toml_edit::value(v);
                    }
                }
            }
        }
        doc.to_string()
    }
}

pub(crate) fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), etcetera::home_dir()) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests;
