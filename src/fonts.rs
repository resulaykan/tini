//! Yazı tipleri: Windows'ta Segoe UI, macOS'ta sistem yazı tipleri.
//!
//! Dosyaları belleğe okumak yerine eşliyoruz (memory map). Böylece sayfalar işletim
//! sisteminin ortak önbelleğinde duruyor, bizim sürecimizin hesabına yazılmıyor.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use egui::epaint::text::{
    FallbackRequest, FontData, FontInsert, FontPriority, FontProvider, FontTweak, InsertFontFamily,
};
use egui::{Context, FontDefinitions, FontFamily, FontId};

#[cfg(windows)]
const REGULAR: (&str, u32) = ("segoeui.ttf", 0);
#[cfg(windows)]
const BOLD: (&str, u32) = ("seguisb.ttf", 0);

#[cfg(target_os = "macos")]
const REGULAR: (&str, u32) = ("HelveticaNeue.ttc", 0);
#[cfg(target_os = "macos")]
const BOLD: (&str, u32) = ("HelveticaNeue.ttc", 1);

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let regular = load(REGULAR.0, REGULAR.1)
        .or_else(|| load("SFNS.ttf", 0))
        .or_else(|| load("Supplemental/Arial.ttf", 0))
        .or_else(|| load("arial.ttf", 0));
    let bold = load(BOLD.0, BOLD.1)
        .or_else(|| load("Supplemental/Arial Bold.ttf", 0))
        .or_else(|| regular.clone());
    for (name, data) in [("normal", regular), ("kalin", bold)] {
        if let Some(data) = data {
            fonts.font_data.insert(name.into(), Arc::new(data));
        }
    }
    let normal = vec!["normal".to_owned()];
    fonts.families.insert(FontFamily::Proportional, normal.clone());
    fonts.families.insert(FontFamily::Monospace, normal);
    fonts.families.insert(bold_family(), vec!["kalin".into(), "normal".into()]);
    ctx.set_fonts(fonts);
    ctx.add_font_provider(Arc::new(OtherScripts));
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

fn bold_family() -> FontFamily {
    FontFamily::Name("kalin".into())
}

/// Ana yazı tipinde olmayan harfler (Korece, Japonca, emoji…) ilk göründüklerinde yüklenir.
struct OtherScripts;

impl FontProvider for OtherScripts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let (file, index) = font_file(request.cluster.chars().next()?);
        let family = InsertFontFamily {
            family: request.family.clone(),
            priority: FontPriority::Lowest,
        };
        Some(FontInsert::new(file, load(file, index)?, vec![family]))
    }
}

/// Harfi içeren sistem yazı tipi ve (`.ttc` dosyalarında) kaçıncı sırada olduğu.
#[cfg(windows)]
fn font_file(c: char) -> (&'static str, u32) {
    match u32::from(c) {
        0x0E00..=0x0EFF => ("leelawui.ttf", 0),                       // Tay, Lao
        0x0900..=0x0DFF => ("Nirmala.ttf", 0),                        // Hint yazıları
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7FF => ("malgun.ttf", 0), // Korece
        0x3040..=0x30FF | 0xFF00..=0xFFEF => ("YuGothR.ttc", 0),      // Japonca
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => ("msyh.ttc", 0), // Çince
        0x1F000..=0x1FBFF => ("seguiemj.ttf", 0),                     // emoji
        _ => ("seguisym.ttf", 0),                                     // işaretler
    }
}

#[cfg(target_os = "macos")]
fn font_file(c: char) -> (&'static str, u32) {
    match u32::from(c) {
        0x0E00..=0x0EFF => ("ThonburiUI.ttc", 0),                     // Tay, Lao
        0x0900..=0x0DFF => ("Kohinoor.ttc", 0),                       // Hint yazıları
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7FF => ("AppleSDGothicNeo.ttc", 0), // Korece
        0x3040..=0x30FF | 0xFF00..=0xFFEF => ("Hiragino Sans GB.ttc", 0), // Japonca
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => ("Hiragino Sans GB.ttc", 0), // Çince
        _ => ("Apple Symbols.ttf", 0),                                // işaretler / semboller
    }
}

fn load(file: &str, index: u32) -> Option<FontData> {
    #[cfg(windows)]
    let dir = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from("C:/Windows"), PathBuf::from).join("Fonts");
    #[cfg(target_os = "macos")]
    let dir = PathBuf::from("/System/Library/Fonts");

    let file = File::open(dir.join(file)).ok()?;
    // SAFETY: eşlenen sistem yazı tipi dosyası salt okunur ve kullanılırken değişmiyor.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(FontData { font: Arc::new(map), index, tweak: FontTweak::default() })
}
