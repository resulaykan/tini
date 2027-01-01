//! Derleme betiği. Windows'ta exe'nin simgesi: `.res` dosyasını elle yazıp bağlayıcıya veriyoruz.
//! macOS'ta `macos/` klasöründeki Objective-C köprüsü: clang ile derleyip programa bağlıyoruz.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("src/mark.rs");

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/mark.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // Bu betik derleyen bilgisayarda çalışıyor; önemli olan programın çalışacağı sistem.
    match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "windows" => icon(&out),
        "macos" if cfg!(target_os = "macos") => bridge(&out),
        "macos" => println!("cargo:warning=macOS köprüsü yalnızca Mac'te derlenir; burada ancak `cargo check` olur"),
        system => panic!("{system} desteklenmiyor"),
    }
}

/// `macos/` içindeki dosyaları tek kitaplık yapıp bağlar.
fn bridge(out: &Path) {
    let run = |command: &mut Command| {
        let status = command.status().unwrap_or_else(|e| panic!("{command:?}: {e}"));
        assert!(status.success(), "{command:?} başarısız oldu");
    };
    let library = out.join("libtini_macos_bridge.a");
    let _ = std::fs::remove_file(&library);
    let mut archive = Command::new("ar");
    archive.arg("crs").arg(&library);
    for name in ["bridge", "metal"] {
        let source = format!("macos/{name}.m");
        println!("cargo:rerun-if-changed={source}");
        let object = out.join(format!("tini_macos_{name}.o"));
        run(Command::new("clang").args(["-c", "-fobjc-arc", "-O2", &source, "-o"]).arg(&object));
        archive.arg(object);
    }
    run(&mut archive);
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=tini_macos_bridge");
    for framework in [
        "AppKit", "AVFoundation", "CoreMedia", "Foundation", "IOSurface", "MediaPlayer", "Metal",
        "QuartzCore", "Security",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn icon(out: &Path) {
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
    let path = out.join("tini.res");
    std::fs::write(&path, file).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

/// Tek kayıt: başlık, ardından dört bayta tamamlanmış veri.
fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut entry = [data.len() as u32, 32].map(u32::to_le_bytes).concat();
    entry.extend([0xFFFF, kind, 0xFFFF, id].map(u16::to_le_bytes).concat());
    entry.extend([0; 16]);
    entry.extend(data);
    entry.resize(entry.len().next_multiple_of(4), 0);
    entry
}

/// Simgenin içindeki resim: BMP başlığı, alttan üste mavi-yeşil-kırmızı-saydamlık, boş maske.
fn image(size: u32) -> Vec<u8> {
    let mut image = [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].map(u32::to_le_bytes).concat();
    for row in icon_pixels(size).chunks(size as usize * 4).rev() {
        image.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    image.resize(image.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    image
}
