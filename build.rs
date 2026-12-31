//! Platform derleme betiği: Windows'ta `.res` simgesi, macOS'ta AppKit/MediaPlayer köprüsü.

use std::path::Path;

#[cfg(target_os = "windows")]
include!("src/mark.rs");

#[cfg(target_os = "windows")]
const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
#[cfg(target_os = "windows")]
const RT_ICON: u16 = 3;
#[cfg(target_os = "windows")]
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/mark.rs");

    #[cfg(target_os = "windows")]
    build_windows_icon();

    #[cfg(target_os = "macos")]
    build_macos_bridge();
}

#[cfg(target_os = "macos")]
fn build_macos_bridge() {
    println!("cargo:rerun-if-changed=macos/bridge.m");
    println!("cargo:rerun-if-changed=macos/metal.m");
    let out_dir = Path::new(&std::env::var_os("OUT_DIR").unwrap()).to_path_buf();
    let bridge_obj = out_dir.join("tini_macos_bridge.o");
    let metal_obj = out_dir.join("tini_macos_metal.o");
    let lib = out_dir.join("libtini_macos_bridge.a");

    for (src, obj) in [("macos/bridge.m", &bridge_obj), ("macos/metal.m", &metal_obj)] {
        let status = std::process::Command::new("clang")
            .args(["-c", "-fobjc-arc", "-O2", src, "-o"])
            .arg(obj)
            .status()
            .expect("clang çalıştırılamadı");
        assert!(status.success(), "{src} derlenemedi");
    }

    let status = std::process::Command::new("ar")
        .args(["crus"])
        .arg(&lib)
        .arg(&bridge_obj)
        .arg(&metal_obj)
        .status()
        .expect("ar çalıştırılamadı");
    assert!(status.success(), "libtini_macos_bridge.a oluşturulamadı");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=tini_macos_bridge");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=IOSurface");
    println!("cargo:rustc-link-lib=framework=MediaPlayer");
    println!("cargo:rustc-link-lib=framework=Metal");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
    println!("cargo:rustc-link-lib=framework=Security");
}

#[cfg(target_os = "windows")]
fn build_windows_icon() {
    let mut file = resource(0, 0, &[]); // her .res böyle boş bir kayıtla başlıyor
    let mut group = [0u16, 1, SIZES.len() as u16].map(u16::to_le_bytes).concat();
    for (id, size) in (1..).zip(SIZES) {
        let image = image(size);
        file.extend(resource(RT_ICON, id, &image));
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]); // 256 buraya 0 diye yazılıyor
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    file.extend(resource(RT_GROUP_ICON, 1, &group));
    let path = Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("tini.res");
    std::fs::write(&path, file).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

#[cfg(target_os = "windows")]
fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut entry = [data.len() as u32, 32].map(u32::to_le_bytes).concat();
    entry.extend([0xFFFF, kind, 0xFFFF, id].map(u16::to_le_bytes).concat());
    entry.extend([0; 16]);
    entry.extend(data);
    entry.resize(entry.len().next_multiple_of(4), 0);
    entry
}

#[cfg(target_os = "windows")]
fn image(size: u32) -> Vec<u8> {
    let mut image = [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].map(u32::to_le_bytes).concat();
    for row in icon_pixels(size).chunks(size as usize * 4).rev() {
        image.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    image.resize(image.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    image
}
