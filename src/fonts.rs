//! Yazı tipleri: Windows'un kendi Segoe UI ailesi.
//!
//! Dosyaları belleğe okumak yerine eşliyoruz (memory map). Böylece sayfalar Windows'un
//! ortak önbelleğinde duruyor, bizim sürecimizin hesabına yazılmıyor.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use egui::epaint::text::{
    FallbackRequest, FontData, FontInsert, FontPriority, FontProvider, FontTweak, InsertFontFamily,
};
use egui::{Context, FontDefinitions, FontFamily, FontId};

const REGULAR: &str = "segoeui.ttf";
const BOLD: &str = "seguisb.ttf";

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let regular = load(REGULAR, 0).or_else(|| load("arial.ttf", 0));
    let bold = load(BOLD, 0).or_else(|| regular.clone());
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

/// Segoe UI'da olmayan harfler (Korece, Japonca, emoji…) ilk göründüklerinde yüklenir.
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

/// Harfi içeren Windows yazı tipi ve (`.ttc` dosyalarında) kaçıncı sırada olduğu.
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

fn load(file: &str, index: u32) -> Option<FontData> {
    let windows = std::env::var_os("WINDIR").map_or_else(|| "C:/Windows".into(), PathBuf::from);
    let file = File::open(windows.join("Fonts").join(file)).ok()?;
    // SAFETY: eşlenen dosya biz okurken değişmemeli. Windows, kurulu yazı tiplerini
    // yönetici izni olmadan yazmaya karşı koruyor ve kullanılırken değiştirmiyor.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(FontData { font: Arc::new(map), index, tweak: FontTweak::default() })
}
