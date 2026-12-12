//! Reads Task Proxy's theme packages (`themes/<id>/package.json`, described in `themes/README.md`)
//! into Fabric UI themes, and says everything wrong with one: its ids, names and versions, its
//! categories, each theme's colours and look, and whether each theme reads well
//! (`Theme::unreadable`). The tests in `tests/packages.rs` check every package in the repository.

use fabric_ui::themes::{self, Category};
use fabric_ui::{
    Glows, HeadingStyle, Look, Mark, Palette, SegmentLook, Texture, Theme, hex, luminance,
};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// The seven colours of a theme, in the order `Palette::from_hex` takes them.
pub const COLORS: [&str; 7] = [
    "background",
    "title",
    "primary",
    "secondary",
    "tertiary",
    "active",
    "button",
];

/// The parts of a theme's `look`.
const LOOK: [&str; 7] = [
    "headingFont",
    "headingCaps",
    "headingStyle",
    "mark",
    "texture",
    "segment",
    "glows",
];

/// The longest id Task Proxy takes.
pub const MAX_ID: usize = 64;

/// A package that reads well.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub categories: Vec<NewCategory>,
    pub themes: Vec<PackageTheme>,
}

/// A category a package adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCategory {
    pub id: String,
    pub name: String,
}

/// One theme of a package.
#[derive(Clone, Debug, PartialEq)]
pub struct PackageTheme {
    pub id: String,
    pub name: String,
    pub category: String,
    pub dark: bool,
    /// Background, title, primary, secondary, tertiary, active and button, as `0xrrggbb`.
    pub colors: [u32; 7],
    pub look: Look,
}

impl PackageTheme {
    /// The theme, made as Task Proxy makes it.
    pub fn theme(&self) -> Theme {
        Theme::from_palette(&Palette::from_hex(self.dark, self.colors), &self.look)
    }
}

/// Whether `id` is an id Task Proxy takes: a lower case letter first, then lower case letters,
/// digits and dashes, at most `MAX_ID` characters.
pub fn is_slug(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= MAX_ID
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Whether `version` is `major.minor.patch`, each a number.
pub fn is_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A colour written `#rrggbb`, as `0xrrggbb`.
pub fn parse_color(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Whether a background is dark, as Fabric UI tells a dark theme from a light one.
pub fn is_dark_background(rgb: u32) -> bool {
    luminance(hex(rgb)) < 0.18
}

/// The text at `key`, trimmed, when it's there and not empty.
fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The package in `json`, read from the folder `folder`, or everything wrong with it, each
/// naming the package (and the theme or category it's about).
pub fn check(folder: &str, json: &str) -> Result<Package, Vec<String>> {
    let mut bad: Vec<String> = Vec::new();
    let root: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(e) => return Err(vec![format!("{folder}: not JSON: {e}")]),
    };
    let Some(root) = root.as_object() else {
        return Err(vec![format!("{folder}: not a JSON object")]);
    };

    let id = text(root, "id").unwrap_or_default().to_string();
    if id != folder {
        bad.push(format!("{folder}: id {id:?} isn't its folder's name"));
    }
    if !is_slug(&id) {
        bad.push(format!("{folder}: id {id:?} isn't a lower case letter followed by lower case letters, digits and dashes, at most {MAX_ID} long"));
    }
    let version = text(root, "version").unwrap_or_default().to_string();
    if !is_version(&version) {
        bad.push(format!(
            "{folder}: version {version:?} isn't major.minor.patch"
        ));
    }
    let name = text(root, "name").unwrap_or_default().to_string();
    if name.is_empty() {
        bad.push(format!("{folder}: no name"));
    }
    let description = text(root, "description").unwrap_or_default().to_string();
    if description.is_empty() {
        bad.push(format!("{folder}: no description"));
    }
    check_credits(folder, root, &mut bad);
    let categories = read_categories(folder, root, &mut bad);

    let mut themes = Vec::new();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    match root.get("themes").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => {
            for (i, value) in list.iter().enumerate() {
                if let Some(theme) = read_theme(folder, i, value, &categories, &mut bad) {
                    if !ids.insert(theme.id.clone()) {
                        bad.push(format!("{folder}: theme id {:?} is used twice", theme.id));
                    }
                    if !names.insert(theme.name.to_lowercase()) {
                        bad.push(format!(
                            "{folder}: theme name {:?} is used twice",
                            theme.name
                        ));
                    }
                    themes.push(theme);
                }
            }
        }
        _ => bad.push(format!("{folder}: no themes")),
    }

    // Each new category is shown with its light themes beside its dark ones (counting the themes
    // refused for something else, which say so on their own)
    let listed: Vec<(&str, bool)> = root
        .get("themes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(|t| {
            (
                text(t, "category").unwrap_or_default(),
                t.get("dark").and_then(Value::as_bool).unwrap_or(false),
            )
        })
        .collect();
    for c in &categories {
        let of = |dark: bool| {
            listed
                .iter()
                .filter(|(category, d)| *category == c.id && *d == dark)
                .count()
        };
        if of(false) == 0 || of(true) == 0 {
            bad.push(format!(
                "{folder}: category {:?} needs a light and a dark theme (has {} light, {} dark)",
                c.id,
                of(false),
                of(true)
            ));
        }
    }

    if bad.is_empty() {
        Ok(Package {
            id,
            name,
            version,
            description,
            categories,
            themes,
        })
    } else {
        Err(bad)
    }
}

/// Credits, when there are any: each names the work, its author, its licence and where it is.
fn check_credits(folder: &str, root: &Map<String, Value>, bad: &mut Vec<String>) {
    let Some(credits) = root.get("credits") else {
        return;
    };
    let Some(list) = credits.as_array() else {
        bad.push(format!("{folder}: credits isn't a list"));
        return;
    };
    for (i, credit) in list.iter().enumerate() {
        let Some(credit) = credit.as_object() else {
            bad.push(format!("{folder}: credit {} isn't an object", i + 1));
            continue;
        };
        for key in ["name", "author", "license", "url"] {
            if text(credit, key).is_none() {
                bad.push(format!("{folder}: credit {} has no {key}", i + 1));
            }
        }
    }
}

/// The categories a package declares.
fn read_categories(
    folder: &str,
    root: &Map<String, Value>,
    bad: &mut Vec<String>,
) -> Vec<NewCategory> {
    let mut categories: Vec<NewCategory> = Vec::new();
    let Some(value) = root.get("categories") else {
        return categories;
    };
    let Some(list) = value.as_array() else {
        bad.push(format!("{folder}: categories isn't a list"));
        return categories;
    };
    for (i, c) in list.iter().enumerate() {
        let Some(c) = c.as_object() else {
            bad.push(format!("{folder}: category {} isn't an object", i + 1));
            continue;
        };
        let id = text(c, "id").unwrap_or_default().to_string();
        let name = text(c, "name").unwrap_or_default().to_string();
        if !is_slug(&id) {
            bad.push(format!("{folder}: category id {id:?} isn't a lower case letter followed by lower case letters, digits and dashes, at most {MAX_ID} long"));
        }
        if Category::from_id(&id).is_some() {
            bad.push(format!("{folder}: category {id:?} is one of Task Proxy's own, which a package uses without declaring"));
        }
        if name.is_empty() {
            bad.push(format!("{folder}: category {id:?} has no name"));
        }
        if categories.iter().any(|known| known.id == id) {
            bad.push(format!("{folder}: category {id:?} is declared twice"));
        }
        categories.push(NewCategory { id, name });
    }
    categories
}

/// One theme, or `None` when what's wrong with it is in `bad`.
fn read_theme(
    folder: &str,
    index: usize,
    value: &Value,
    categories: &[NewCategory],
    bad: &mut Vec<String>,
) -> Option<PackageTheme> {
    let before = bad.len();
    let Some(t) = value.as_object() else {
        bad.push(format!("{folder}: theme {} isn't an object", index + 1));
        return None;
    };
    let id = text(t, "id").unwrap_or_default().to_string();
    let at = format!(
        "{folder}: theme {:?}",
        if id.is_empty() {
            format!("#{}", index + 1)
        } else {
            id.clone()
        }
    );
    if !is_slug(&id) {
        bad.push(format!("{at}: id isn't a lower case letter followed by lower case letters, digits and dashes, at most {MAX_ID} long"));
    }
    let name = text(t, "name").unwrap_or_default().to_string();
    if name.is_empty() {
        bad.push(format!("{at}: no name"));
    } else if let Some(builtin) = themes::ALL
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(&name))
    {
        bad.push(format!(
            "{at}: name {name:?} is Task Proxy's own theme {:?}",
            builtin.name
        ));
    }
    let category = text(t, "category").unwrap_or_default().to_string();
    if Category::from_id(&category).map(Category::id) != Some(category.as_str())
        && !categories.iter().any(|c| c.id == category)
    {
        bad.push(format!(
            "{at}: category {category:?} is neither Task Proxy's nor one the package declares"
        ));
    }
    let dark = match t.get("dark") {
        Some(Value::Bool(b)) => *b,
        _ => {
            bad.push(format!("{at}: dark isn't true or false"));
            false
        }
    };

    let mut colors = [0u32; 7];
    match t.get("colors").and_then(Value::as_object) {
        Some(given) => {
            for key in given.keys().filter(|k| !COLORS.contains(&k.as_str())) {
                bad.push(format!(
                    "{at}: colour {key:?} isn't one of {}",
                    COLORS.join(", ")
                ));
            }
            for (slot, key) in COLORS.iter().enumerate() {
                match given
                    .get(*key)
                    .and_then(Value::as_str)
                    .and_then(parse_color)
                {
                    Some(rgb) => colors[slot] = rgb,
                    None => bad.push(format!(
                        "{at}: colour {key} isn't #rrggbb: {}",
                        given
                            .get(*key)
                            .map(Value::to_string)
                            .unwrap_or_else(|| "missing".into())
                    )),
                }
            }
        }
        None => bad.push(format!("{at}: no colors")),
    }

    let look = read_look(&at, t.get("look"), bad);
    if bad.len() > before {
        return None;
    }
    if is_dark_background(colors[0]) != dark {
        bad.push(format!(
            "{at}: dark is {dark}, but its background #{:06x} is {}",
            colors[0],
            if dark { "light" } else { "dark" }
        ));
        return None;
    }
    let theme = PackageTheme {
        id,
        name,
        category,
        dark,
        colors,
        look,
    };
    let unreadable = theme.theme().unreadable();
    if !unreadable.is_empty() {
        bad.push(format!(
            "{at}: doesn't read well: {}",
            unreadable.join("; ")
        ));
        return None;
    }
    Some(theme)
}

/// A theme's look, every part by Fabric UI's names.
fn read_look(at: &str, value: Option<&Value>, bad: &mut Vec<String>) -> Look {
    let mut look = Look::default();
    let Some(value) = value else { return look };
    let Some(given) = value.as_object() else {
        bad.push(format!("{at}: look isn't an object"));
        return look;
    };
    for key in given.keys().filter(|k| !LOOK.contains(&k.as_str())) {
        bad.push(format!(
            "{at}: look {key:?} isn't one of {}",
            LOOK.join(", ")
        ));
    }
    if let Some(caps) = given.get("headingCaps") {
        match caps.as_bool() {
            Some(caps) => look.heading_caps = caps,
            None => bad.push(format!("{at}: headingCaps isn't true or false")),
        }
    }
    let mut named = |key: &str| -> Option<String> {
        let value = given.get(key)?;
        match value.as_str() {
            Some(name) => Some(name.to_string()),
            None => {
                bad.push(format!("{at}: {key} isn't text"));
                None
            }
        }
    };
    let font = named("headingFont");
    let style = named("headingStyle");
    let mark = named("mark");
    let texture = named("texture");
    let segment = named("segment");
    let glows = named("glows");
    let mut unknown =
        |key: &str, name: &str| bad.push(format!("{at}: {key} {name:?} isn't one Fabric UI knows"));
    if let Some(name) = font {
        match themes::heading_font(&name) {
            Some(families) => look.heading_family = families,
            None => unknown("headingFont", &name),
        }
    }
    if let Some(name) = style {
        match HeadingStyle::named(&name) {
            Some(s) => look.heading_style = s,
            None => unknown("headingStyle", &name),
        }
    }
    if let Some(name) = mark {
        match Mark::named(&name) {
            Some(m) => look.mark = Some(m),
            None => unknown("mark", &name),
        }
    }
    if let Some(name) = texture {
        match Texture::named(&name) {
            Some(t) => look.texture = Some(t),
            None => unknown("texture", &name),
        }
    }
    if let Some(name) = segment {
        match SegmentLook::named(&name) {
            Some(s) => look.segment = s,
            None => unknown("segment", &name),
        }
    }
    if let Some(name) = glows {
        match Glows::named(&name) {
            Some(g) => look.glows = g,
            None => unknown("glows", &name),
        }
    }
    look
}

/// Every theme name used by more than one package (ignoring case), each naming the packages.
pub fn clashing_names(packages: &[Package]) -> Vec<String> {
    let mut seen: Vec<(String, &str, &str)> = Vec::new();
    let mut bad = Vec::new();
    for p in packages {
        for t in &p.themes {
            let key = t.name.to_lowercase();
            if let Some((_, other, other_theme)) = seen
                .iter()
                .find(|(k, other, _)| *k == key && *other != p.id)
            {
                bad.push(format!(
                    "{}: theme {:?} is named {:?}, as {other}'s theme {other_theme:?} is",
                    p.id, t.id, t.name
                ));
            }
            seen.push((key, &p.id, &t.id));
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package with one category and a light and a dark theme in it, with `light` and `dark`
    /// as each theme's extra fields or overrides.
    fn package(category: &str, light: &str, dark: &str) -> String {
        format!(
            r##"{{
  "id": "sample", "name": "Sample", "version": "1.0.0", "description": "Two themes to check.",
  "categories": [{{ "id": "{category}", "name": "Sample" }}],
  "themes": [
    {{ "id": "day", "name": "Sample Day", "category": "{category}", "dark": false,
       "colors": {{ "background": "#fafafa", "title": "#1e3a8a", "primary": "#2563eb", "secondary": "#e0e7ff",
                   "tertiary": "#9333ea", "active": "#047857", "button": "#1d4ed8" }},
       "look": {{ "headingFont": "rounded", "mark": "circle", "texture": "dots", "segment": "card", "glows": "top" {light} }} }},
    {{ "id": "night", "name": "Sample Night", "category": "{category}", "dark": true,
       "colors": {{ "background": "#101418", "title": "#1c2128", "primary": "#60a5fa", "secondary": "#2a3038",
                   "tertiary": "#f472b6", "active": "#34d399", "button": "#3b82f6" }},
       "look": {{ "headingFont": "tech", "headingCaps": true, "headingStyle": "glow", "mark": "bolt", "texture": "grid", "segment": "neon" {dark} }} }}
  ]
}}"##
        )
    }

    fn problems(folder: &str, json: &str) -> Vec<String> {
        check(folder, json).err().unwrap_or_default()
    }

    #[test]
    fn a_good_package_is_read_into_themes() {
        let p = check("sample", &package("sample-tab", "", "")).unwrap();
        assert_eq!(
            (
                p.id.as_str(),
                p.version.as_str(),
                p.categories.len(),
                p.themes.len()
            ),
            ("sample", "1.0.0", 1, 2)
        );
        assert_eq!(p.themes[0].colors[0], 0xfafafa);
        assert_eq!(p.themes[1].look.segment, SegmentLook::Neon);
        assert_eq!(p.themes[1].look.mark, Some(Mark::Bolt));
        assert!(p.themes[1].look.heading_caps);
        assert!(!p.themes[0].theme().is_dark() && p.themes[1].theme().is_dark());
    }

    #[test]
    fn ids_start_with_a_letter_and_use_lower_case_digits_and_dashes() {
        for good in ["arcade", "eight-bit", "a1", "x"] {
            assert!(is_slug(good), "{good}");
        }
        for bad in [
            "",
            "8-bit",
            "-arcade",
            "Arcade",
            "eight_bit",
            "eight bit",
            "ä",
        ] {
            assert!(!is_slug(bad), "{bad}");
        }
        assert!(is_slug(&"a".repeat(MAX_ID)));
        assert!(!is_slug(&"a".repeat(MAX_ID + 1)));
    }

    #[test]
    fn versions_are_three_numbers() {
        assert!(is_version("1.0.0") && is_version("10.20.300"));
        for bad in ["1.0", "1.0.0.0", "v1.0.0", "1..0", "1.0.x", ""] {
            assert!(!is_version(bad), "{bad}");
        }
    }

    #[test]
    fn a_bad_colour_is_refused() {
        assert_eq!(parse_color("#1a2B3c"), Some(0x1a2b3c));
        for bad in ["1a2b3c", "#1a2b3", "#1a2b3c4", "#gggggg", "#fff"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        let json = package("sample-tab", "", "").replace("\"#60a5fa\"", "\"#60a5f\"");
        let bad = problems("sample", &json);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(
            bad[0].starts_with("sample: theme \"night\": colour primary isn't #rrggbb"),
            "{bad:?}"
        );
    }

    #[test]
    fn an_unknown_look_is_refused() {
        let json = package("sample-tab", ", \"headingStyle\": \"wobbly\"", "")
            .replace("\"bolt\"", "\"pacman\"");
        let bad = problems("sample", &json);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(
            bad.iter()
                .any(|b| b.contains("theme \"day\": headingStyle \"wobbly\"")),
            "{bad:?}"
        );
        assert!(
            bad.iter()
                .any(|b| b.contains("theme \"night\": mark \"pacman\"")),
            "{bad:?}"
        );
        let json = package("sample-tab", ", \"headingFont\": \"pixel\"", "");
        assert!(
            problems(
                "sample",
                &json.replacen("\"headingFont\": \"rounded\", ", "", 1)
            )
            .iter()
            .any(|b| b.contains("headingFont \"pixel\""))
        );
        let json = package("sample-tab", ", \"sparkles\": true", "");
        assert!(
            problems("sample", &json)
                .iter()
                .any(|b| b.contains("look \"sparkles\""))
        );
    }

    #[test]
    fn a_built_in_category_id_is_not_declared_again() {
        let bad = problems("sample", &package("space", "", ""));
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(
            bad[0].contains("category \"space\" is one of Task Proxy's own"),
            "{bad:?}"
        );
        // Used without declaring it, it's fine
        let json = package("space", "", "").replace(
            r#""categories": [{ "id": "space", "name": "Sample" }],"#,
            "",
        );
        assert!(
            check("sample", &json).is_ok(),
            "{:?}",
            problems("sample", &json)
        );
    }

    #[test]
    fn an_unknown_category_is_refused() {
        let json = package("sample-tab", "", "").replacen(
            "\"category\": \"sample-tab\"",
            "\"category\": \"retro\"",
            1,
        );
        let bad = problems("sample", &json);
        assert!(
            bad.iter()
                .any(|b| b.contains("theme \"day\": category \"retro\" is neither")),
            "{bad:?}"
        );
        // and the category declared is left without a light theme
        assert!(
            bad.iter().any(|b| b.contains(
                "category \"sample-tab\" needs a light and a dark theme (has 0 light, 1 dark)"
            )),
            "{bad:?}"
        );
    }

    #[test]
    fn an_unreadable_palette_is_refused() {
        // A light background said to be dark: its code and messages are drawn dark on a light page
        let json = package("sample-tab", "", "").replacen("\"dark\": false", "\"dark\": true", 1);
        let bad = problems("sample", &json);
        assert!(
            bad.iter()
                .any(|b| b
                    .contains("theme \"day\": dark is true, but its background #fafafa is light")),
            "{bad:?}"
        );
        // and made anyway, it doesn't read
        let t = PackageTheme {
            id: "day".into(),
            name: "Day".into(),
            category: "sample-tab".into(),
            dark: true,
            colors: [
                0xfafafa, 0x1e3a8a, 0x2563eb, 0xe0e7ff, 0x9333ea, 0x047857, 0x1d4ed8,
            ],
            look: Look::default(),
        };
        assert!(!t.theme().unreadable().is_empty());
    }

    #[test]
    fn package_ids_names_and_versions_are_checked() {
        let json = package("sample-tab", "", "")
            .replace("\"version\": \"1.0.0\"", "\"version\": \"1.0\"")
            .replace(
                "\"description\": \"Two themes to check.\"",
                "\"description\": \" \"",
            );
        let bad = problems("other", &json);
        assert!(
            bad.iter()
                .any(|b| b == "other: id \"sample\" isn't its folder's name"),
            "{bad:?}"
        );
        assert!(
            bad.iter()
                .any(|b| b == "other: version \"1.0\" isn't major.minor.patch"),
            "{bad:?}"
        );
        assert!(bad.iter().any(|b| b == "other: no description"), "{bad:?}");
        assert!(
            problems(
                "Sample",
                &package("sample-tab", "", "").replace("\"id\": \"sample\"", "\"id\": \"Sample\"")
            )
            .iter()
            .any(|b| b.contains("isn't a lower case letter"))
        );
    }

    #[test]
    fn theme_names_are_their_own() {
        let json = package("sample-tab", "", "").replace("Sample Night", "midnight");
        assert!(
            problems("sample", &json)
                .iter()
                .any(|b| b.contains("name \"midnight\" is Task Proxy's own theme \"Midnight\""))
        );
        let json = package("sample-tab", "", "").replace("Sample Night", "SAMPLE DAY");
        assert!(
            problems("sample", &json)
                .iter()
                .any(|b| b.contains("theme name \"SAMPLE DAY\" is used twice"))
        );
        let json = package("sample-tab", "", "").replace("\"id\": \"night\"", "\"id\": \"day\"");
        assert!(
            problems("sample", &json)
                .iter()
                .any(|b| b.contains("theme id \"day\" is used twice"))
        );
        let a = check("sample", &package("sample-tab", "", "")).unwrap();
        let mut b = a.clone();
        b.id = "copy".into();
        assert_eq!(
            clashing_names(&[a.clone(), b]),
            [
                "copy: theme \"day\" is named \"Sample Day\", as sample's theme \"day\" is",
                "copy: theme \"night\" is named \"Sample Night\", as sample's theme \"night\" is"
            ]
        );
        assert!(clashing_names(&[a]).is_empty());
    }

    #[test]
    fn credits_name_their_author_licence_and_place() {
        let json = package("sample-tab", "", "").replace("\"categories\"", r#""credits": [{ "name": "Palette", "author": "Someone", "url": "https://example.com" }], "categories""#);
        assert_eq!(
            problems("sample", &json),
            ["sample: credit 1 has no license"]
        );
    }
}
