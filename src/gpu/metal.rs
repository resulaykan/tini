//! Apple Metal ile çizim; kartla konuşan kısmı `macos/metal.m` içinde.

use std::collections::HashSet;
use std::ffi::{CStr, c_char, c_void};
use std::mem::size_of;
use std::ptr::NonNull;

use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ImageData, Primitive, Vertex, WHITE_UV};
use egui::{ClippedPrimitive, Color32, ColorImage, TextureFilter, TextureId, pos2};

use crate::raster::Area;

// `macos/metal.m` içindeki `MTLVertexDescriptor` yerleşimiyle birebir eşleşmeli.
const _: () = {
    assert!(size_of::<Vertex>() == 20);
    assert!(std::mem::offset_of!(Vertex, pos) == 0);
    assert!(std::mem::offset_of!(Vertex, uv) == 8);
    assert!(std::mem::offset_of!(Vertex, color) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
struct MetalDraw {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    texture_id: u64,
    index_count: u32,
    index_start: u32,
    base_vertex: i32,
}

unsafe extern "C" {
    fn tini_macos_metal_new(
        ns_view: *mut c_void,
        name_buf: *mut c_char,
        name_cap: usize,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> *mut c_void;
    fn tini_macos_metal_free(raw: *mut c_void);
    fn tini_macos_metal_resize(raw: *mut c_void, width: u32, height: u32) -> i32;
    fn tini_macos_metal_texture_set(
        raw: *mut c_void,
        tex_id: u64,
        width: u32,
        height: u32,
        rgba: *const u8,
        smooth: i32,
    ) -> i32;
    fn tini_macos_metal_texture_patch(
        raw: *mut c_void,
        tex_id: u64,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        rgba: *const u8,
    ) -> i32;
    fn tini_macos_metal_texture_free(raw: *mut c_void, tex_id: u64);
    fn tini_macos_metal_paint(
        raw: *mut c_void,
        bg_r: f32,
        bg_g: f32,
        bg_b: f32,
        bg_a: f32,
        screen_w: f32,
        screen_h: f32,
        vertices: *const c_void,
        vertex_bytes: usize,
        indices: *const u32,
        index_count: usize,
        draws: *const MetalDraw,
        draw_count: usize,
    ) -> i32;
}

fn key(id: TextureId) -> u64 {
    match id {
        TextureId::Managed(n) => n.wrapping_shl(1),
        TextureId::User(n) => n.wrapping_shl(1) | 1,
    }
}

pub struct Gpu {
    raw: NonNull<c_void>,
    size: (u32, u32),
    textures: HashSet<u64>,
    missed: bool,
    pub name: String,
}

impl Gpu {
    pub fn new(window: crate::shell::NativeWindow) -> Result<Self, String> {
        let mut name_buf = [0 as c_char; 128];
        let mut err_buf = [0 as c_char; 256];
        // SAFETY: `window` canlı bir `NSView*`; tamponlar çağrı boyunca geçerli.
        let ptr = unsafe {
            tini_macos_metal_new(
                window,
                name_buf.as_mut_ptr(),
                name_buf.len(),
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        let Some(raw) = NonNull::new(ptr) else {
            let err = unsafe { CStr::from_ptr(err_buf.as_ptr()) }.to_string_lossy().into_owned();
            return Err(if err.is_empty() { "Metal başlatılamadı".into() } else { err });
        };
        let name = unsafe { CStr::from_ptr(name_buf.as_ptr()) }.to_string_lossy().trim().to_owned();
        Ok(Self { raw, size: (0, 0), textures: HashSet::new(), missed: false, name })
    }

    pub fn upload(&mut self, id: TextureId, image: &ColorImage, smooth: bool) -> Result<(), String> {
        let [width, height] = image.resolution();
        let k = key(id);
        let ok = unsafe {
            tini_macos_metal_texture_set(
                self.raw.as_ptr(),
                k,
                width as u32,
                height as u32,
                image.pixels().as_ptr().cast::<u8>(),
                i32::from(smooth),
            )
        };
        if ok != 0 {
            return Err("Metal dokusu yüklenemedi".into());
        }
        self.textures.insert(k);
        Ok(())
    }

    pub fn update_textures(&mut self, delta: &TexturesDelta) -> Result<(), String> {
        for (id, patches) in &delta.set {
            let k = key(*id);
            for patch in patches {
                let ImageData::Color(image) = &patch.image;
                let [width, height] = image.resolution();
                if let Some([left, top]) = patch.pos
                    && self.textures.contains(&k)
                {
                    let ok = unsafe {
                        tini_macos_metal_texture_patch(
                            self.raw.as_ptr(),
                            k,
                            left as u32,
                            top as u32,
                            width as u32,
                            height as u32,
                            image.pixels().as_ptr().cast::<u8>(),
                        )
                    };
                    if ok != 0 {
                        return Err("Metal dokusu güncellenemedi".into());
                    }
                } else {
                    let smooth = patch.options.magnification == TextureFilter::Linear;
                    self.upload(*id, image, smooth)?;
                }
            }
        }
        Ok(())
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            let k = key(*id);
            self.textures.remove(&k);
            unsafe { tini_macos_metal_texture_free(self.raw.as_ptr(), k) };
        }
    }

    pub fn resize(&mut self, size: (u32, u32)) -> Result<(), String> {
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        let ok = unsafe { tini_macos_metal_resize(self.raw.as_ptr(), size.0, size.1) };
        if ok != 0 {
            return Err("Metal tamponu boyutlandırılamadı".into());
        }
        self.size = size;
        Ok(())
    }

    pub fn paint(
        &mut self,
        areas: &[Area],
        background: Color32,
        scale: f32,
        primitives: &[ClippedPrimitive],
    ) -> Result<(), String> {
        if self.size.0 == 0 || self.size.1 == 0 || areas.is_empty() {
            return Ok(());
        }
        let (mut vertices, mut indices) = (Vec::<Vertex>::new(), Vec::<u32>::new());
        for area in areas {
            let base = vertices.len() as u32;
            let corners = [(area.x0, area.y0), (area.x1, area.y0), (area.x0, area.y1), (area.x1, area.y1)];
            vertices.extend(corners.map(|(x, y)| Vertex {
                pos: pos2(x as f32 / scale, y as f32 / scale),
                uv: WHITE_UV,
                color: background,
            }));
            indices.extend([0, 1, 2, 2, 1, 3].map(|i| base + i));
        }

        let mut calls = Vec::new();
        for ClippedPrimitive { clip_rect, primitive } in primitives {
            let Primitive::Mesh(mesh) = primitive else { continue };
            let edge = |at: f32, limit: u32| ((at * scale).round().max(0.0) as u32).min(limit) as i32;
            let clip = Area {
                x0: edge(clip_rect.min.x, self.size.0),
                y0: edge(clip_rect.min.y, self.size.1),
                x1: edge(clip_rect.max.x, self.size.0),
                y1: edge(clip_rect.max.y, self.size.1),
            };
            if !clip.is_empty() && !mesh.indices.is_empty() {
                let (base, start) = (vertices.len() as i32, indices.len() as u32);
                calls.push((clip, key(mesh.texture_id), mesh.indices.len() as u32, start, base));
                vertices.extend_from_slice(&mesh.vertices);
                indices.extend_from_slice(&mesh.indices);
            }
        }

        let default_tex = key(TextureId::default());
        let mut draws = Vec::with_capacity(areas.len() * (calls.len() + 1));
        for (i, area) in areas.iter().enumerate() {
            let ground = (*area, default_tex, 6u32, i as u32 * 6, 0i32);
            for (clip, tex, count, start, base) in std::iter::once(&ground).chain(&calls) {
                let c = clip.intersect(*area);
                if !c.is_empty() {
                    draws.push(MetalDraw {
                        x0: c.x0,
                        y0: c.y0,
                        x1: c.x1,
                        y1: c.y1,
                        texture_id: *tex,
                        index_count: *count,
                        index_start: *start,
                        base_vertex: *base,
                    });
                }
            }
        }

        let [r, g, b, a] = background.to_array().map(|v| f32::from(v) / 255.0);
        let ok = unsafe {
            tini_macos_metal_paint(
                self.raw.as_ptr(),
                r,
                g,
                b,
                a,
                self.size.0 as f32 / scale,
                self.size.1 as f32 / scale,
                vertices.as_ptr().cast::<c_void>(),
                vertices.len() * size_of::<Vertex>(),
                indices.as_ptr(),
                indices.len(),
                draws.as_ptr(),
                draws.len(),
            )
        };
        if ok < 0 {
            return Err("Metal çizimi başarısız oldu".into());
        }
        self.missed = ok > 0;
        Ok(())
    }

    /// Son kare ekrana çıkmadı mı? Çıkmadıysa içindeki değişiklikler yeniden çizilmeli.
    pub fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe { tini_macos_metal_free(self.raw.as_ptr()) };
    }
}
