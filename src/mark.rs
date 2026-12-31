// Tını'nın simgesi: kırmızı yuvarlakta üç ses çubuğu. Dosya taşımamak için kodla çiziliyor.
// `build.rs` de bunu içine alıp exe'nin simgesini üretiyor; başka modüle bağlanmasın.

/// `size`×`size` piksel; her biri kırmızı, yeşil, mavi, saydamlık.
pub fn icon_pixels(size: u32) -> Vec<u8> {
    const RED: [u8; 3] = [0xFF, 0x00, 0x33];
    /// Çubuğun ortası ve yarı yüksekliği, simgenin boyuna oranla.
    const BARS: [(f32, f32); 3] = [(0.328, 0.14), (0.5, 0.25), (0.672, 0.19)];
    let size = size as f32;
    // Pikselin ne kadarı şeklin içinde? Kenarlar böylece küçük boyda da yumuşak.
    let inside = |distance: f32| (0.5 - distance).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity((size * size) as usize * 4);
    for i in 0..(size * size) as u32 {
        let [x, y] = [i % size as u32, i / size as u32].map(|at| at as f32 + 0.5);
        let bar = BARS.iter().map(|(middle, half)| {
            let wide = inside((x - middle * size).abs() - 0.047 * size);
            wide * inside((y - size / 2.0).abs() - half * size)
        });
        let bar = bar.fold(0.0, f32::max);
        let [r, g, b] = RED.map(|color| (f32::from(color) + (255.0 - f32::from(color)) * bar) as u8);
        let edge = inside((x - size / 2.0).hypot(y - size / 2.0) - size / 2.0 + 0.5);
        rgba.extend_from_slice(&[r, g, b, (edge * 255.0) as u8]);
    }
    rgba
}
