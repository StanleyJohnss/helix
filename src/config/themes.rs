//! The same file format and ID lookup as HelixThemeFile and HelixAppearance.
//! Unknown fields and unsupported fonts/options remain in the file for the Mac.
use anyhow::{Context, Result, ensure};
use icu_normalizer::ComposingNormalizerBorrowed;
use serde_json::Value;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(super) const BUILT_INS: &[&str] = &[
    "instrument",
    "gouache",
    "cyberpunk",
    "blueprint",
    "zine",
    "ledger",
    "night-shift",
    "phosphor",
    "washi",
    "notebook",
    "botanical",
    "bauhaus",
];

const COLORS: &[&str] = &[
    "canvas", "side", "surface", "well", "ink", "output", "muted", "line", "frame", "hover", "row",
    "rowInk", "bubble", "send", "sendInk", "mint", "azure", "iris", "rose", "moss", "bad", "amber",
];
const EXTRA: &[&str] = &[
    "popover",
    "faint",
    "composerLine",
    "press",
    "selection",
    "tint",
    "rowMark",
    "knob",
    "machine",
    "accentText",
    "toggle",
];
const SYNTAX: &[&str] = &["string", "literal", "keyword", "name", "removed"];

pub(super) fn hex(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

// Foundation trims zero-width spaces too, and treats format characters as controls.
fn trimmed(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{200b}')
}

fn valid_name(name: &str) -> bool {
    static CONTROLS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"[\p{Cc}\p{Cf}]").expect("valid control character classes")
    });
    !name.is_empty() && !CONTROLS.is_match(name)
}

fn custom_id(id: &str) -> Result<()> {
    ensure!(
        valid_name(id)
            && id == trimmed(id)
            && !matches!(id, "." | "..")
            && !id.contains(['/', '\\', ':']),
        "Use a theme ID without path separators or control characters."
    );
    ensure!(
        !BUILT_INS.contains(&id.to_lowercase().as_str()),
        "Built-in theme IDs are reserved."
    );
    Ok(())
}

// The decoder checks types even for a palette or title echo the theme doesn't use.
fn color(value: &Value, used: bool) -> bool {
    value.as_str().is_some_and(|s| !used || hex(s))
}

fn opacity(value: &Value, used: bool) -> bool {
    value
        .as_f64()
        .is_some_and(|n| !used || (0.0..=1.0).contains(&n))
}

fn palette(mode: &str, value: &Value, used: bool) -> Result<()> {
    ensure!(value.is_object(), "Expected a {mode} palette.");
    for key in COLORS {
        let v = &value[*key];
        ensure!(
            v.is_null() || color(v, used),
            "Use #RRGGBB for {mode}.{key}."
        );
    }
    for section in ["syntax", "extra", "alpha", "contrast"] {
        if value[section].is_null() {
            continue;
        }
        let fields = value[section]
            .as_object()
            .with_context(|| format!("Expected a {mode}.{section} object."))?;
        for (key, v) in fields {
            let known = match section {
                "syntax" => SYNTAX.contains(&key.as_str()),
                "extra" => EXTRA.contains(&key.as_str()),
                _ => COLORS.contains(&key.as_str()) || EXTRA.contains(&key.as_str()),
            };
            if known {
                let valid = if section == "alpha" {
                    opacity(v, used)
                } else {
                    color(v, used)
                };
                ensure!(valid, "Check {mode}.{section}.{key}.");
            }
        }
    }
    Ok(())
}

fn offset(v: &Value, used: bool) -> bool {
    ["x", "y"]
        .iter()
        .all(|k| v[*k].as_f64().is_some_and(|n| !used || n.abs() <= 10_000.0))
        && color(&v["color"], used)
        && (v["darkColor"].is_null() || color(&v["darkColor"], used))
        && ["alpha", "darkAlpha"]
            .iter()
            .all(|k| v[*k].is_null() || opacity(&v[*k], used))
}

fn stroke(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| n > 0.0 && n <= 10_000.0)
}

pub(super) fn validate(theme: &Value) -> Result<&str> {
    let fields = theme
        .as_object()
        .context("Expected one custom_theme object.")?;
    let id = trimmed(theme["id"].as_str().context("Supply a custom_theme id.")?);
    custom_id(id)?;
    for (mode, other) in [("light", "dark"), ("dark", "light")] {
        if !theme[mode].is_null() {
            palette(mode, &theme[mode], theme["modes"] != other)?;
        }
    }
    for (key, v) in fields {
        if v.is_null() {
            continue;
        }
        let valid = match key.as_str() {
            "name" => v.as_str().is_some_and(|s| valid_name(trimmed(s))),
            "modes" | "textFace" | "headFace" | "monoFace" | "corner" | "texture" | "decor"
            | "mark" => v.is_string(),
            "capitals" | "glow" | "underline" | "inks" => v.is_boolean(),
            "headScale" => v.as_f64().is_some_and(|n| n > 0.0 && n <= 10.0),
            "radius" | "frame" => v.as_f64().is_some_and(|n| (0.0..=10_000.0).contains(&n)),
            "strand" => stroke(v),
            "strandDash" => v.as_array().is_some_and(|a| a.iter().all(stroke)),
            "turn" => v.as_f64().is_some_and(|n| n > 0.0),
            "lift" => offset(v, true),
            "echo" => v
                .as_array()
                .is_some_and(|a| a.iter().enumerate().all(|(i, item)| offset(item, i < 2))),
            _ => true,
        };
        ensure!(valid, "Check custom_theme.{key}.");
    }
    twist(theme)?;
    Ok(id)
}

// A single palette can supply both modes. A top-level twist fills missing
// gradients, then a lone gradient supplies both sides.
fn twist(theme: &Value) -> Result<()> {
    let (light, dark) = (&theme["light"], &theme["dark"]);
    let (day, night) = match theme["modes"].as_str() {
        Some("light") => (light, light),
        Some("dark") => (dark, dark),
        Some("both") => (light, dark),
        _ if light.is_null() => (dark, dark),
        _ if dark.is_null() => (light, light),
        _ => (light, dark),
    };
    for v in [theme, light, dark].map(|p| &p["twist"]) {
        ensure!(
            v.is_null() || v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            "Expected a twist array of colors."
        );
    }
    let [day, night] =
        [day, night].map(|p| p["twist"].as_array().or_else(|| theme["twist"].as_array()));
    if let Some(first) = day.or(night) {
        let (day, night) = (day.unwrap_or(first), night.unwrap_or(first));
        ensure!(
            !day.is_empty()
                && day.len() == night.len()
                && day.iter().chain(night).all(|v| color(v, true)),
            "Use the same number of #RRGGBB twist colors in both modes."
        );
    }
    Ok(())
}

// As in Appearance, an unreadable or broken file does not hide other themes.
fn read(path: &Path) -> Option<Value> {
    let stem = path.file_stem()?.to_str()?;
    if stem.starts_with('.') || !path.extension()?.eq_ignore_ascii_case("json") || !path.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let mut file: Value = serde_json::from_slice(json).ok()?;
    if file.is_object() && file["id"].is_null() {
        file["id"] = stem.into();
    }
    Some(file)
}

/// Match by ID, even for imports named differently. Swift strings compare
/// canonically equivalent Unicode forms as equal, including Finder filenames.
fn find(dir: &Path, id: &str) -> Result<Option<(PathBuf, Value)>> {
    custom_id(id)?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let wanted = nfc.normalize(id);
    let folded = wanted.to_lowercase();
    let mut found = None;
    for entry in entries {
        let path = entry?.path();
        let Some(file) = read(&path) else {
            continue;
        };
        let Ok(candidate) = validate(&file) else {
            continue;
        };
        let candidate = nfc.normalize(candidate);
        if candidate.to_lowercase() == folded {
            ensure!(
                candidate == wanted && found.is_none(),
                "Use a unique theme ID with its exact capitalization."
            );
            found = Some((path, file));
        }
    }
    Ok(found)
}

pub(super) fn resolve(dir: &Path, id: &str) -> Result<Option<(PathBuf, Value)>> {
    if BUILT_INS.contains(&id) {
        return Ok(None);
    }
    let existing = find(dir, id)?.context("Unknown theme ID.")?;
    Ok(Some(existing))
}

pub(super) fn target(dir: &Path, id: &str) -> Result<PathBuf> {
    if let Some((path, _)) = find(dir, id)? {
        // Rename the content at the original location, preserving links
        // into an owner's shared themes folder.
        if path.is_symlink() {
            return Ok(path.canonicalize()?);
        }
        return Ok(path);
    }
    // Keep dot-prefixed IDs visible, as when duplicating a theme in Appearance.
    let prefix = if id.starts_with('.') { "theme" } else { "" };
    let path = dir.join(format!("{prefix}{id}.json"));
    ensure!(
        !path.try_exists()? && !path.is_symlink(),
        "The theme filename is already in use."
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_follow_imported_ids_without_overwriting_unrelated_themes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("harbor.json");
        fs::write(&file, r#"{"id":"ocean"}"#)?;
        assert_eq!(target(dir.path(), "ocean")?, file);
        assert!(target(dir.path(), "harbor").is_err());
        Ok(())
    }

    #[test]
    fn replacing_a_linked_theme_keeps_the_link() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join("tide.json");
        let source = dir.path().join("tide.data");
        fs::write(&source, r#"{"id":"tide"}"#)?;
        std::os::unix::fs::symlink(&source, &link)?;
        let path = target(dir.path(), "tide")?;
        let edit = tempfile::NamedTempFile::new_in(dir.path())?;
        fs::write(edit.path(), r#"{"id":"tide","name":"New Tide"}"#)?;
        edit.persist(path)?;
        assert!(link.is_symlink() && fs::read_to_string(source)?.contains("New Tide"));
        Ok(())
    }

    #[test]
    fn ambiguous_ids_are_neither_selectable_nor_writable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("Cafe\u{301}.json"), "{}")?;
        let (file, theme) = resolve(dir.path(), "Café")?.context("Missing custom theme")?;
        assert_eq!(target(dir.path(), validate(&theme)?)?, file);
        fs::write(dir.path().join("other.JSON"), r#"{"id":"café"}"#)?;
        assert!(resolve(dir.path(), "Café").is_err());
        assert!(target(dir.path(), "café").is_err());
        Ok(())
    }
}
