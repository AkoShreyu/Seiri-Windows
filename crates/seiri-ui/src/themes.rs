//! 15 built-in themes plus `theme.toml` and Zed JSON theme loaders with live switching.

use std::path::{Path, PathBuf};

use gpui::{App, Hsla, rgb, rgba};
use serde::Deserialize;

use crate::accent;
use crate::fonts;
use crate::palette::{BackdropMode, Palette, wash};

/// Palette keys recognized in `theme.toml`.
pub const COLOR_KEYS: &[&str] = &[
    "window_bg",
    "titlebar_bg",
    "sidebar_bg",
    "commandbar_bg",
    "content_bg",
    "card_bg",
    "bar_bg",
    "tile_bg",
    "tile_hover",
    "border",
    "divider",
    "text",
    "text_secondary",
    "text_tertiary",
    "accent",
    "accent_text",
    "hover",
    "pressed",
    "selection",
    "selection_border",
    "tab_active",
    "danger",
];

/// Where a theme came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSource {
    Builtin,
    Toml,
    ZedJson,
}

/// Summary descriptor used by theme pickers in Settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub dark: bool,
    pub preview: [u32; 3],
    pub source: ThemeSource,
    pub font: Option<String>,
}

/// Parsed theme definition with optional dark/light color overrides.
#[derive(Debug, Clone)]
pub struct LoadedTheme {
    pub summary: ThemeSummary,
    pub dark_colors: Vec<(String, Hsla)>,
    pub light_colors: Vec<(String, Hsla)>,
    pub text_percent: Option<u16>,
}

struct BuiltinSpec {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    dark: bool,
    preview: [u32; 3],
    colors: &'static [(&'static str, &'static str)],
}

const BUILTIN_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        id: "dark",
        name: "Seiri Dark",
        description: "Default MicaAlt dark theme (#101418 title bar, #0E1518 sidebar, #192933 command bar)",
        dark: true,
        preview: [0x101418, 0x192933, 0x60CDFF],
        colors: &[],
    },
    BuiltinSpec {
        id: "light",
        name: "Seiri Light",
        description: "Windows 11 Fluent light theme with soft translucent surfaces",
        dark: false,
        preview: [0xF3F3F3, 0xFFFFFF, 0x005FB8],
        colors: &[],
    },
    BuiltinSpec {
        id: "black",
        name: "OLED Black",
        description: "Pure black surfaces for OLED displays",
        dark: true,
        preview: [0x000000, 0x0C1014, 0x60CDFF],
        colors: &[],
    },
    BuiltinSpec {
        id: "deep-tide",
        name: "Deep Tide",
        description: "Deep sea blues with a teal accent",
        dark: true,
        preview: [0x0E1A24, 0x152633, 0x3DD6C6],
        colors: &[
            ("window_bg", "#0E1A24CC"),
            ("titlebar_bg", "#0B151EE6"),
            ("sidebar_bg", "#0A141CEB"),
            ("commandbar_bg", "#132938ED"),
            ("content_bg", "#10202CD9"),
            ("card_bg", "#152633"),
            ("bar_bg", "#0B151EEB"),
            ("tab_active", "#182D3D"),
            ("accent", "#3DD6C6"),
            ("accent_text", "#071816"),
            ("text", "#EAF4F8"),
            ("text_secondary", "#9FB8C7"),
        ],
    },
    BuiltinSpec {
        id: "glacier",
        name: "Glacier",
        description: "Cool greys with a clear cobalt accent",
        dark: false,
        preview: [0xE9EEF3, 0xFFFFFF, 0x1F5FBF],
        colors: &[
            ("window_bg", "#E9EEF3CC"),
            ("titlebar_bg", "#DFE6EDE6"),
            ("sidebar_bg", "#EBF0F5EC"),
            ("commandbar_bg", "#DDE7F4ED"),
            ("content_bg", "#F8FAFCDE"),
            ("card_bg", "#FFFFFF"),
            ("bar_bg", "#DFE6EDEB"),
            ("tab_active", "#FFFFFF"),
            ("accent", "#1F5FBF"),
            ("accent_text", "#FFFFFF"),
            ("text", "#16202A"),
            ("text_secondary", "#4E5D6C"),
        ],
    },
    BuiltinSpec {
        id: "charcoal",
        name: "Charcoal",
        description: "Neutral charcoal with a warm amber accent",
        dark: true,
        preview: [0x1B1C1F, 0x232428, 0xF0A64A],
        colors: &[
            ("window_bg", "#1B1C1FCC"),
            ("titlebar_bg", "#16171AE8"),
            ("sidebar_bg", "#141518EB"),
            ("commandbar_bg", "#26231FED"),
            ("content_bg", "#1F2024D9"),
            ("card_bg", "#27282D"),
            ("bar_bg", "#16171AEB"),
            ("tab_active", "#2A2B30"),
            ("accent", "#F0A64A"),
            ("accent_text", "#1B1408"),
            ("text", "#F2F2F3"),
            ("text_secondary", "#A6A8AE"),
        ],
    },
    BuiltinSpec {
        id: "ink",
        name: "Ink",
        description: "Blue-black ink with a vivid cobalt accent",
        dark: true,
        preview: [0x12151C, 0x1A1F29, 0x6E9BFF],
        colors: &[
            ("window_bg", "#12151CCC"),
            ("titlebar_bg", "#0F1218E8"),
            ("sidebar_bg", "#0D1016EB"),
            ("commandbar_bg", "#182136ED"),
            ("content_bg", "#151922D9"),
            ("card_bg", "#1C212C"),
            ("bar_bg", "#0F1218EB"),
            ("tab_active", "#212734"),
            ("accent", "#6E9BFF"),
            ("accent_text", "#0B1220"),
            ("text", "#EDF1FA"),
            ("text_secondary", "#9AA6BF"),
        ],
    },
    BuiltinSpec {
        id: "vampire",
        name: "Vampire",
        description: "Deep plum with a pink-crimson accent",
        dark: true,
        preview: [0x1E1A24, 0x29232F, 0xFF5C8A],
        colors: &[
            ("window_bg", "#1E1A24CC"),
            ("titlebar_bg", "#18141DE8"),
            ("sidebar_bg", "#15121AEB"),
            ("commandbar_bg", "#2D1E2BED"),
            ("content_bg", "#221D29D9"),
            ("card_bg", "#2B2434"),
            ("bar_bg", "#18141DEB"),
            ("tab_active", "#322A3D"),
            ("accent", "#FF5C8A"),
            ("accent_text", "#1A0910"),
            ("text", "#F8EFF4"),
            ("text_secondary", "#BBA8B6"),
        ],
    },
    BuiltinSpec {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        description: "Soothing pastel dark theme with mauve accent",
        dark: true,
        preview: [0x1E1E2E, 0x181825, 0xCBA6F7],
        colors: &[
            ("window_bg", "#1E1E2ECC"),
            ("titlebar_bg", "#181825EB"),
            ("sidebar_bg", "#11111BEB"),
            ("commandbar_bg", "#26233AED"),
            ("content_bg", "#1E1E2EE0"),
            ("card_bg", "#313244"),
            ("bar_bg", "#181825EB"),
            ("tab_active", "#313244"),
            ("border", "#45475A88"),
            ("divider", "#45475A66"),
            ("accent", "#CBA6F7"),
            ("accent_text", "#11111B"),
            ("text", "#CDD6F4"),
            ("text_secondary", "#A6ADC8"),
            ("text_tertiary", "#6C7086"),
            ("danger", "#F38BA8"),
        ],
    },
    BuiltinSpec {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        description: "Warm pastel light theme with lavender accent",
        dark: false,
        preview: [0xEFF1F5, 0xE6E9EF, 0x8839EF],
        colors: &[
            ("window_bg", "#EFF1F5CC"),
            ("titlebar_bg", "#E6E9EFE8"),
            ("sidebar_bg", "#DCE0E8EB"),
            ("commandbar_bg", "#E4DFF2ED"),
            ("content_bg", "#EFF1F5E6"),
            ("card_bg", "#FFFFFF"),
            ("bar_bg", "#E6E9EFEB"),
            ("tab_active", "#FFFFFF"),
            ("border", "#BCC0CC99"),
            ("divider", "#BCC0CC77"),
            ("accent", "#8839EF"),
            ("accent_text", "#FFFFFF"),
            ("text", "#4C4F69"),
            ("text_secondary", "#6C6F85"),
            ("text_tertiary", "#8C8FA1"),
            ("danger", "#D20F39"),
        ],
    },
    BuiltinSpec {
        id: "nord",
        name: "Nord",
        description: "Arctic north-bluish palette with frost cyan accent",
        dark: true,
        preview: [0x2E3440, 0x3B4252, 0x88C0D0],
        colors: &[
            ("window_bg", "#2E3440CC"),
            ("titlebar_bg", "#272C36EB"),
            ("sidebar_bg", "#242933EB"),
            ("commandbar_bg", "#323D4AED"),
            ("content_bg", "#2E3440E0"),
            ("card_bg", "#3B4252"),
            ("bar_bg", "#272C36EB"),
            ("tab_active", "#434C5E"),
            ("border", "#4C566A88"),
            ("divider", "#4C566A66"),
            ("accent", "#88C0D0"),
            ("accent_text", "#2E3440"),
            ("text", "#ECEFF4"),
            ("text_secondary", "#D8DEE9"),
            ("text_tertiary", "#8F9BB0"),
            ("danger", "#BF616A"),
        ],
    },
    BuiltinSpec {
        id: "tokyo-night",
        name: "Tokyo Night",
        description: "Clean dark indigo palette inspired by Tokyo city lights",
        dark: true,
        preview: [0x1A1B26, 0x16161E, 0x7AA2F7],
        colors: &[
            ("window_bg", "#1A1B26CC"),
            ("titlebar_bg", "#16161EEB"),
            ("sidebar_bg", "#13141CEB"),
            ("commandbar_bg", "#1E2438ED"),
            ("content_bg", "#1A1B26E0"),
            ("card_bg", "#24283B"),
            ("bar_bg", "#16161EEB"),
            ("tab_active", "#292E42"),
            ("border", "#3B426188"),
            ("divider", "#3B426166"),
            ("accent", "#7AA2F7"),
            ("accent_text", "#15161E"),
            ("text", "#C0CAF5"),
            ("text_secondary", "#9AA5CE"),
            ("text_tertiary", "#565F89"),
            ("danger", "#F7768E"),
        ],
    },
    BuiltinSpec {
        id: "dracula",
        name: "Dracula",
        description: "Classic dark theme with purple and cyan highlights",
        dark: true,
        preview: [0x282A36, 0x21222C, 0xBD93F9],
        colors: &[
            ("window_bg", "#282A36CC"),
            ("titlebar_bg", "#21222CEB"),
            ("sidebar_bg", "#1E1F29EB"),
            ("commandbar_bg", "#2E2B42ED"),
            ("content_bg", "#282A36E0"),
            ("card_bg", "#343746"),
            ("bar_bg", "#21222CEB"),
            ("tab_active", "#44475A"),
            ("border", "#6272A466"),
            ("divider", "#6272A444"),
            ("accent", "#BD93F9"),
            ("accent_text", "#1E1F29"),
            ("text", "#F8F8F2"),
            ("text_secondary", "#BFBFBF"),
            ("text_tertiary", "#6272A4"),
            ("danger", "#FF5555"),
        ],
    },
    BuiltinSpec {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        description: "Retro groove warm dark palette with orange accent",
        dark: true,
        preview: [0x282828, 0x1D2021, 0xFE8019],
        colors: &[
            ("window_bg", "#282828CC"),
            ("titlebar_bg", "#1D2021EB"),
            ("sidebar_bg", "#1B1D1EEB"),
            ("commandbar_bg", "#32271FED"),
            ("content_bg", "#282828E0"),
            ("card_bg", "#3C3836"),
            ("bar_bg", "#1D2021EB"),
            ("tab_active", "#3C3836"),
            ("border", "#50494588"),
            ("divider", "#50494566"),
            ("accent", "#FE8019"),
            ("accent_text", "#1D2021"),
            ("text", "#EBDBB2"),
            ("text_secondary", "#D5C4A1"),
            ("text_tertiary", "#928374"),
            ("danger", "#FB4934"),
        ],
    },
    BuiltinSpec {
        id: "solarized-dark",
        name: "Solarized Dark",
        description: "Ethan Schoonover's precision dark teal palette",
        dark: true,
        preview: [0x002B36, 0x073642, 0x268BD2],
        colors: &[
            ("window_bg", "#002B36CC"),
            ("titlebar_bg", "#073642EB"),
            ("sidebar_bg", "#052B35EB"),
            ("commandbar_bg", "#0C3E4DED"),
            ("content_bg", "#002B36E0"),
            ("card_bg", "#073642"),
            ("bar_bg", "#073642EB"),
            ("tab_active", "#094352"),
            ("border", "#586E7566"),
            ("divider", "#586E7544"),
            ("accent", "#268BD2"),
            ("accent_text", "#FDF6E3"),
            ("text", "#93A1A1"),
            ("text_secondary", "#839496"),
            ("text_tertiary", "#657B83"),
            ("danger", "#DC322F"),
        ],
    },
];

/// Return summaries for all 15 built-in themes.
#[must_use]
pub fn builtin_summaries() -> Vec<ThemeSummary> {
    BUILTIN_SPECS
        .iter()
        .map(|spec| ThemeSummary {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            dark: spec.dark,
            preview: spec.preview,
            source: ThemeSource::Builtin,
            font: None,
        })
        .collect()
}

/// Default themes folder (`%LOCALAPPDATA%\Seiri\themes` on Windows).
#[must_use]
pub fn default_themes_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Seiri").join("themes"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").into()))
            .map(|dir| PathBuf::from(dir).join("seiri").join("themes"))
    }
}

/// Parse `#RRGGBB` or `#RRGGBBAA` hex string into `Hsla`.
#[must_use]
pub fn parse_hex(s: &str) -> Option<Hsla> {
    let h = s.trim().strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(rgb(v).into()),
        8 => Some(rgba(v).into()),
        _ => None,
    }
}

fn hsla_to_rgb24(color: Hsla) -> u32 {
    let c = color.to_rgb();
    let ch = |f: f32| (f.clamp(0., 1.) * 255.0).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

/// Decode UTF-8 or UTF-16 (with BOM) theme file bytes into text.
#[must_use]
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    let units = |be: bool| {
        bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if be {
                    u16::from_be_bytes(*c)
                } else {
                    u16::from_le_bytes(*c)
                }
            })
            .collect::<Vec<u16>>()
    };
    match bytes {
        [0xFF, 0xFE, ..] => String::from_utf16(&units(false)).ok(),
        [0xFE, 0xFF, ..] => String::from_utf16(&units(true)).ok(),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

/// Parse a `theme.toml` file (compatible with `rustyfiles` `[dark]` / `[light]` tables).
///
/// # Errors
///
/// Returns an error if the bytes are invalid text or invalid TOML.
pub fn parse_toml_theme(id: &str, name: &str, bytes: &[u8]) -> Result<LoadedTheme, String> {
    let text = decode_text(bytes).ok_or_else(|| "theme.toml is not UTF-8 or UTF-16".to_string())?;
    let table: toml::Table = text
        .parse()
        .map_err(|err: toml::de::Error| err.to_string())?;
    let read_side = |key: &str| -> Vec<(String, Hsla)> {
        let Some(toml::Value::Table(sub)) = table.get(key) else {
            return Vec::new();
        };
        sub.iter()
            .filter(|(k, _)| COLOR_KEYS.contains(&k.as_str()))
            .filter_map(|(k, v)| v.as_str().and_then(parse_hex).map(|c| (k.clone(), c)))
            .collect()
    };
    let font = table
        .get("font")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        .map(str::to_string);
    let text_percent = table
        .get("text_percent")
        .and_then(|v| v.as_integer())
        .filter(|n| (75..=125).contains(n))
        .map(|n| n as u16);

    let dark_colors = read_side("dark");
    let light_colors = read_side("light");
    let prefer_dark = !dark_colors.is_empty() || light_colors.is_empty();
    let sample_set = if prefer_dark {
        &dark_colors
    } else {
        &light_colors
    };
    let find_rgb = |key: &str, fallback: u32| -> u32 {
        sample_set
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, c)| hsla_to_rgb24(*c))
            .unwrap_or(fallback)
    };

    Ok(LoadedTheme {
        summary: ThemeSummary {
            id: id.to_string(),
            name: name.to_string(),
            description: "Custom theme.toml".to_string(),
            dark: prefer_dark,
            preview: [
                find_rgb("window_bg", if prefer_dark { 0x101418 } else { 0xF3F3F3 }),
                find_rgb(
                    "commandbar_bg",
                    if prefer_dark { 0x192933 } else { 0xEAECEF },
                ),
                find_rgb("accent", if prefer_dark { 0x60CDFF } else { 0x005FB8 }),
            ],
            source: ThemeSource::Toml,
            font,
        },
        dark_colors,
        light_colors,
        text_percent,
    })
}

#[derive(Debug, Deserialize)]
struct ZedThemeFile {
    #[serde(default)]
    themes: Vec<ZedThemeEntry>,
}

#[derive(Debug, Deserialize)]
struct ZedThemeEntry {
    name: String,
    #[serde(default)]
    appearance: String,
    #[serde(default)]
    style: serde_json::Map<String, serde_json::Value>,
}

/// Parse a Zed `.json` theme file (one or more variants inside `"themes"`).
///
/// # Errors
///
/// Returns an error if the JSON does not match Zed's theme schema.
pub fn parse_zed_theme(id_prefix: &str, bytes: &[u8]) -> Result<Vec<LoadedTheme>, String> {
    let text = decode_text(bytes).ok_or_else(|| "Zed theme is not UTF-8".to_string())?;
    let parsed: ZedThemeFile = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    if parsed.themes.is_empty() {
        return Err("Zed theme file contains no entries in `themes`".to_string());
    }
    let single = parsed.themes.len() == 1;
    let mut out = Vec::with_capacity(parsed.themes.len());
    for entry in parsed.themes {
        let dark = !entry.appearance.eq_ignore_ascii_case("light");
        let slug = sanitize_slug(&entry.name);
        let id = if single {
            format!("zed:{id_prefix}")
        } else {
            format!("zed:{id_prefix}:{slug}")
        };
        let pick = |keys: &[&str]| -> Option<Hsla> {
            keys.iter().find_map(|key| {
                entry
                    .style
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .and_then(parse_hex)
            })
        };
        let mut colors = Vec::new();
        let mut push = |target: &str, keys: &[&str]| {
            if let Some(c) = pick(keys) {
                colors.push((target.to_string(), c));
            }
        };
        push("window_bg", &["background"]);
        push("titlebar_bg", &["title_bar.background", "background"]);
        push(
            "sidebar_bg",
            &["panel.background", "surface.background", "background"],
        );
        push(
            "commandbar_bg",
            &["toolbar.background", "surface.background", "background"],
        );
        push("content_bg", &["editor.background", "background"]);
        push(
            "card_bg",
            &["elevated_surface.background", "surface.background"],
        );
        push(
            "bar_bg",
            &[
                "status_bar.background",
                "title_bar.background",
                "background",
            ],
        );
        push(
            "tab_active",
            &["tab.active_background", "elevated_surface.background"],
        );
        push("border", &["border", "border.variant"]);
        push("divider", &["border.variant", "border"]);
        push("text", &["text"]);
        push("text_secondary", &["text.muted"]);
        push("text_tertiary", &["text.placeholder", "text.disabled"]);
        push("accent", &["text.accent", "border.focused"]);
        push("hover", &["element.hover", "ghost_element.hover"]);
        push("pressed", &["element.active", "ghost_element.active"]);
        push("selection", &["element.selected", "text.accent"]);
        push("selection_border", &["border.selected", "text.accent"]);
        push("danger", &["error"]);

        let preview_bg = pick(&["background"]).map_or(0x1E1E2E, hsla_to_rgb24);
        let preview_bar = pick(&[
            "toolbar.background",
            "surface.background",
            "elevated_surface.background",
        ])
        .map_or(preview_bg, hsla_to_rgb24);
        let preview_acc = pick(&["text.accent", "border.focused"]).map_or(0x60CDFF, hsla_to_rgb24);

        let (dark_colors, light_colors) = if dark {
            (colors, Vec::new())
        } else {
            (Vec::new(), colors)
        };
        out.push(LoadedTheme {
            summary: ThemeSummary {
                id,
                name: entry.name,
                description: "Imported Zed theme".to_string(),
                dark,
                preview: [preview_bg, preview_bar, preview_acc],
                source: ThemeSource::ZedJson,
                font: None,
            },
            dark_colors,
            light_colors,
            text_percent: None,
        });
    }
    Ok(out)
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_string()
}

/// Discover custom `.toml` (folder or file) and Zed `.json` themes in `dir`.
#[must_use]
pub fn discover_custom_themes(dir: &Path) -> Vec<LoadedTheme> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            let toml_path = path.join("theme.toml");
            if toml_path.is_file()
                && let Ok(bytes) = std::fs::read(&toml_path)
            {
                match parse_toml_theme(&format!("toml:{file_name}"), &file_name, &bytes) {
                    Ok(theme) => out.push(theme),
                    Err(err) => {
                        tracing::warn!(theme = %file_name, error = %err, "failed to parse theme.toml")
                    }
                }
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
        {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| file_name.clone());
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(theme) = parse_toml_theme(&format!("toml:{stem}"), &stem, &bytes)
            {
                out.push(theme);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| file_name.clone());
            if let Ok(bytes) = std::fs::read(&path) {
                match parse_zed_theme(&stem, &bytes) {
                    Ok(themes) => out.extend(themes),
                    Err(err) => {
                        tracing::warn!(theme = %stem, error = %err, "failed to parse Zed theme JSON")
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.summary
            .name
            .to_lowercase()
            .cmp(&b.summary.name.to_lowercase())
    });
    out
}

/// All available themes: the 15 built-ins plus any custom themes in `custom_dir`.
#[must_use]
pub fn all_themes(custom_dir: Option<&Path>) -> Vec<ThemeSummary> {
    let mut list = builtin_summaries();
    if let Some(dir) = custom_dir {
        list.extend(discover_custom_themes(dir).into_iter().map(|t| t.summary));
    }
    list
}

/// Resolve a theme ID (`"system"`, `"dark"`, `"light"`, any of the 15 built-ins, or custom)
/// into a concrete [`Palette`] and optional font family override.
#[must_use]
pub fn resolve_palette(
    theme_id: &str,
    backdrop: BackdropMode,
    custom_dir: Option<&Path>,
) -> (Palette, Option<String>) {
    let normalized = theme_id.trim();
    if normalized.eq_ignore_ascii_case("system") {
        let base = if accent::apps_use_dark() {
            Palette::seiri_dark()
        } else {
            Palette::light()
        };
        return (base.with_backdrop(backdrop), None);
    }
    if normalized.is_empty()
        || normalized.eq_ignore_ascii_case("dark")
        || normalized.eq_ignore_ascii_case("seiri-dark")
    {
        return (Palette::seiri_dark().with_backdrop(backdrop), None);
    }
    if normalized.eq_ignore_ascii_case("light") || normalized.eq_ignore_ascii_case("seiri-light") {
        return (Palette::light().with_backdrop(backdrop), None);
    }
    if normalized.eq_ignore_ascii_case("black") || normalized.eq_ignore_ascii_case("oled-black") {
        return (Palette::black().with_backdrop(backdrop), None);
    }

    if let Some(spec) = BUILTIN_SPECS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(normalized) || s.name.eq_ignore_ascii_case(normalized))
    {
        let mut p = if spec.dark {
            Palette::seiri_dark()
        } else {
            Palette::light()
        };
        let parsed: Vec<(String, Hsla)> = spec
            .colors
            .iter()
            .filter_map(|(k, v)| parse_hex(v).map(|c| ((*k).to_string(), c)))
            .collect();
        apply_color_overrides(&mut p, &parsed);
        return (p.with_backdrop(backdrop), None);
    }

    if let Some(dir) = custom_dir {
        let customs = discover_custom_themes(dir);
        if let Some(found) = customs.into_iter().find(|t| {
            t.summary.id.eq_ignore_ascii_case(normalized)
                || t.summary.name.eq_ignore_ascii_case(normalized)
        }) {
            let mut p = if found.summary.dark {
                Palette::seiri_dark()
            } else {
                Palette::light()
            };
            let set = if p.dark && !found.dark_colors.is_empty() {
                &found.dark_colors
            } else if !p.dark && !found.light_colors.is_empty() {
                &found.light_colors
            } else if !found.dark_colors.is_empty() {
                &found.dark_colors
            } else {
                &found.light_colors
            };
            apply_color_overrides(&mut p, set);
            // Derive subtle selection and command bar tints if theme left them implicit.
            if !set.iter().any(|(k, _)| k == "selection") {
                p.selection = Hsla {
                    a: 0.16,
                    ..p.accent
                };
            }
            if !set.iter().any(|(k, _)| k == "selection_border") {
                p.selection_border = Hsla {
                    a: 0.58,
                    ..p.accent
                };
            }
            if !set.iter().any(|(k, _)| k == "commandbar_bg") {
                p.commandbar_bg = wash(p.titlebar_bg, p.accent, if p.dark { 0.14 } else { 0.08 });
            }
            return (p.with_backdrop(backdrop), found.summary.font);
        }
    }

    (Palette::seiri_dark().with_backdrop(backdrop), None)
}

/// Apply theme + backdrop + font live across all open windows without restart.
pub fn apply_live(theme_id: &str, backdrop: BackdropMode, custom_dir: Option<&Path>, cx: &mut App) {
    let (palette, font_override) = resolve_palette(theme_id, backdrop, custom_dir);
    let font = fonts::resolve_ui_font(cx, font_override.as_deref());
    palette.install(font, backdrop, cx);
}

fn apply_color_overrides(p: &mut Palette, overrides: &[(String, Hsla)]) {
    for (key, color) in overrides {
        if let Some(slot) = palette_field(p, key) {
            *slot = *color;
        }
    }
}

fn palette_field<'a>(p: &'a mut Palette, key: &str) -> Option<&'a mut Hsla> {
    Some(match key {
        "window_bg" => &mut p.window_bg,
        "titlebar_bg" => &mut p.titlebar_bg,
        "sidebar_bg" => &mut p.sidebar_bg,
        "commandbar_bg" => &mut p.commandbar_bg,
        "content_bg" => &mut p.content_bg,
        "card_bg" => &mut p.card_bg,
        "bar_bg" => &mut p.bar_bg,
        "tile_bg" => &mut p.tile_bg,
        "tile_hover" => &mut p.tile_hover,
        "border" => &mut p.border,
        "divider" => &mut p.divider,
        "text" => &mut p.text,
        "text_secondary" => &mut p.text_secondary,
        "text_tertiary" => &mut p.text_tertiary,
        "accent" => &mut p.accent,
        "accent_text" => &mut p.accent_text,
        "hover" => &mut p.hover,
        "pressed" => &mut p.pressed,
        "selection" => &mut p.selection,
        "selection_border" => &mut p.selection_border,
        "tab_active" => &mut p.tab_active,
        "danger" => &mut p.danger,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifteen_builtin_themes_all_resolve_distinctly() {
        let builtins = builtin_summaries();
        assert_eq!(builtins.len(), 15);
        for theme in &builtins {
            let (palette, _) = resolve_palette(&theme.id, BackdropMode::MicaAlt, None);
            assert_eq!(palette.dark, theme.dark, "dark mismatch for {}", theme.id);
        }
        let (nord, _) = resolve_palette("nord", BackdropMode::MicaAlt, None);
        let (mocha, _) = resolve_palette("catppuccin-mocha", BackdropMode::MicaAlt, None);
        assert_ne!(nord.accent, mocha.accent);
        assert_ne!(nord.commandbar_bg, mocha.commandbar_bg);
        assert_ne!(nord.sidebar_bg, mocha.sidebar_bg);
    }

    #[test]
    fn toml_theme_parses_utf8_and_utf16_bom() {
        let src = "font = \"Inal Sans\"\ntext_percent = 105\n[dark]\naccent = \"#88C0D0\"\ncommandbar_bg = \"#203040\"\n";
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(src.encode_utf16().flat_map(u16::to_le_bytes));
        let parsed = parse_toml_theme("toml:nord", "Nord", &utf16).expect("parse utf16 toml");
        assert_eq!(parsed.summary.font.as_deref(), Some("Inal Sans"));
        assert_eq!(parsed.text_percent, Some(105));
        assert_eq!(parsed.dark_colors.len(), 2);
    }

    #[test]
    fn zed_json_theme_maps_surfaces_and_accents() {
        let json = r##"{
            "name": "One Dark",
            "themes": [
                {
                    "name": "One Dark",
                    "appearance": "dark",
                    "style": {
                        "background": "#282c34",
                        "title_bar.background": "#21252b",
                        "panel.background": "#21252b",
                        "toolbar.background": "#2c313c",
                        "elevated_surface.background": "#2f343f",
                        "text": "#abb2bf",
                        "text.muted": "#5c6370",
                        "text.accent": "#61afef",
                        "error": "#e06c75"
                    }
                }
            ]
        }"##;
        let themes = parse_zed_theme("one-dark", json.as_bytes()).expect("parse zed json");
        assert_eq!(themes.len(), 1);
        assert!(themes[0].summary.dark);
        assert_eq!(themes[0].summary.name, "One Dark");
        assert!(
            themes[0]
                .dark_colors
                .iter()
                .any(|(k, _)| k == "commandbar_bg")
        );
        assert!(themes[0].dark_colors.iter().any(|(k, _)| k == "accent"));
    }

    #[test]
    fn custom_themes_directory_loads_toml_and_zed_json() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-themes-test-{nanos}"));
        std::fs::create_dir_all(dir.join("MyNord")).unwrap();
        std::fs::write(
            dir.join("MyNord").join("theme.toml"),
            "[dark]\naccent = \"#88C0D0\"\ntitlebar_bg = \"#2E3440\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("zed-sample.json"),
            r##"{"themes":[{"name":"Zed Sample","appearance":"light","style":{"background":"#fafafa","text":"#111111","text.accent":"#0066cc"}}]}"##,
        )
        .unwrap();

        let all = all_themes(Some(&dir));
        assert!(all.len() >= 17);
        let (p_toml, _) = resolve_palette("toml:MyNord", BackdropMode::Solid, Some(&dir));
        assert_eq!(p_toml.titlebar_bg, rgb(0x2E3440).into());
        let (p_zed, _) = resolve_palette("zed:zed-sample", BackdropMode::Solid, Some(&dir));
        assert!(!p_zed.dark);
        assert_eq!(p_zed.accent, rgb(0x0066cc).into());

        let _ = std::fs::remove_dir_all(dir);
    }
}
