//! System font loader ensuring crisp Vietnamese diacritics and symbols in `egui`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// Summary of system fonts loaded into `egui`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FontReport {
    pub proportional: Option<String>,
    pub monospace: Option<String>,
    pub symbols: Option<String>,
}

/// Candidate font filenames ordered by visual clarity and Vietnamese coverage on Windows.
const PROPORTIONAL_CANDIDATES: &[&str] = &["segoeui.ttf", "tahoma.ttf", "arial.ttf"];
const MONOSPACE_CANDIDATES: &[&str] = &["CascadiaMono.ttf", "consola.ttf", "lucon.ttf"];
const SYMBOL_CANDIDATES: &[&str] = &["seguisym.ttf"];

/// Loads Vietnamese-capable system fonts into `ctx` while keeping `egui` defaults as fallback.
pub fn configure_fonts(ctx: &egui::Context) -> FontReport {
    let font_dir = windows_fonts_dir();
    let (fonts, report) = build_font_definitions(&font_dir);
    ctx.set_fonts(fonts);
    tracing::info!(
        proportional = ?report.proportional,
        monospace = ?report.monospace,
        symbols = ?report.symbols,
        "Configured UI fonts"
    );
    report
}

/// Builds `FontDefinitions` by inserting the first readable system font for each family
/// ahead of `egui`'s built-in fallback fonts.
pub fn build_font_definitions(font_dir: &Path) -> (FontDefinitions, FontReport) {
    let mut fonts = FontDefinitions::default();
    let mut report = FontReport::default();

    if let Some((name, bytes)) = load_first_existing(font_dir, PROPORTIONAL_CANDIDATES) {
        let key = "scft_ui_proportional".to_owned();
        fonts
            .font_data
            .insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, key);
        }
        report.proportional = Some(name);
    }

    if let Some((name, bytes)) = load_first_existing(font_dir, MONOSPACE_CANDIDATES) {
        let key = "scft_ui_monospace".to_owned();
        fonts
            .font_data
            .insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
            family.insert(0, key);
        }
        report.monospace = Some(name);
    }

    if let Some((name, bytes)) = load_first_existing(font_dir, SYMBOL_CANDIDATES) {
        let key = "scft_ui_symbols".to_owned();
        fonts
            .font_data
            .insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
        // Insert symbols right after the primary font so geometric UI glyphs (→, ▶, ■) render cleanly
        // without overriding Latin/Vietnamese characters.
        for family_key in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(family) = fonts.families.get_mut(&family_key) {
                let idx = usize::min(1, family.len());
                family.insert(idx, key.clone());
            }
        }
        report.symbols = Some(name);
    }

    (fonts, report)
}

fn windows_fonts_dir() -> PathBuf {
    if let Ok(windir) = std::env::var("WINDIR") {
        let candidate = PathBuf::from(windir).join("Fonts");
        if candidate.is_dir() {
            return candidate;
        }
    }
    PathBuf::from(r"C:\Windows\Fonts")
}

fn load_first_existing(font_dir: &Path, candidates: &[&str]) -> Option<(String, Vec<u8>)> {
    for &filename in candidates {
        let path = font_dir.join(filename);
        if let Ok(bytes) = std::fs::read(&path) {
            if !bytes.is_empty() {
                return Some((filename.to_owned(), bytes));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_font_dir_falls_back_cleanly_to_egui_defaults() {
        let (defs, report) = build_font_definitions(Path::new(r"Z:\nonexistent-scft-fonts-dir"));
        assert_eq!(report, FontReport::default());
        assert!(
            !defs.families[&FontFamily::Proportional].is_empty(),
            "egui built-in proportional fallback must remain intact"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_loads_vietnamese_capable_system_fonts() {
        let (defs, report) = build_font_definitions(&windows_fonts_dir());
        assert!(
            report.proportional.is_some(),
            "expected Segoe UI / Tahoma / Arial on Windows"
        );
        assert!(
            report.monospace.is_some(),
            "expected Cascadia Mono / Consolas on Windows"
        );
        assert_eq!(
            defs.families[&FontFamily::Proportional]
                .first()
                .map(String::as_str),
            Some("scft_ui_proportional")
        );
    }
}
