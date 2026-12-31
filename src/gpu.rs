//! Ekran kartıyla çizim (Direct3D 11). `raster.rs`'in yaptığı işin aynısı, başka yoldan.
//!
//! Ayarlardan açılmadıkça bu dosyadaki hiçbir şey çalışmaz ve `d3d11.dll` sürece hiç
//! yüklenmez: ekran kartı sürücüsü tek başına uygulamanın tamamından fazla bellek yiyor.
//! Karşılığında büyük pencerede ve yüksek tazelemeli ekranda her kare bedavaya geliyor.
//!
//! Direct3D'nin mantığı: köşeleri ve resimleri karta yükle, "şu üçgenleri şu resimle boya"
//! de, sonunda arka tamponu ekrana ver. Buradaki `unsafe`lerin hepsi C arayüzü çağrısı.

#![cfg_attr(not(windows), allow(dead_code, unused_variables))]

#[cfg(windows)]
mod d3d11 {
    use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ImageData, Primitive, Vertex, WHITE_UV};
use egui::{ClippedPrimitive, Color32, ColorImage, TextureFilter, TextureId, pos2};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::pD3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32_FLOAT,
    DXGI_MODE_DESC, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory, IDXGISwapChain,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Interface, PCSTR, PCWSTR, Result, s, w};

use crate::raster::Area;

/// `vs` köşeleri yerine koyar, `ps` her pikselin rengini hesaplar. Sondaki küçük titreme
/// `raster.rs`'teki ile aynı: geniş renk geçişlerinde basamak görünmesini önlüyor.
const SHADER: &str = "
cbuffer Screen : register(b0) { float2 size; float2 unused; };
struct Pixel { float4 at : SV_POSITION; float2 uv : TEXCOORD; float4 color : COLOR; };
Pixel vs(float2 at : POSITION, float2 uv : TEXCOORD, float4 color : COLOR) {
    Pixel p;
    p.at = float4(at.x / size.x * 2 - 1, 1 - at.y / size.y * 2, 0, 1);
    p.uv = uv;
    p.color = color;
    return p;
}
Texture2D image : register(t0);
SamplerState pick : register(s0);
static const float ORDER[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };
float4 ps(Pixel p) : SV_TARGET {
    uint2 cell = uint2(p.at.xy) & 3;
    float dither = ORDER[cell.y * 4 + cell.x] / 16 - 0.47;
    return p.color * image.Sample(pick, p.uv) + dither / 255;
}";

struct Texture {
    texture: ID3D11Texture2D,
    view: Option<ID3D11ShaderResourceView>,
    smooth: bool,
}

/// Karttaki, gerektikçe büyüyen tampon.
struct Pool {
    buffer: Option<ID3D11Buffer>,
    bytes: usize,
    kind: D3D11_BIND_FLAG,
}

pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// Pencerenin tamponları. Testte pencere olmadığı için yok.
    swap: Option<IDXGISwapChain>,
    target: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    textures: HashMap<TextureId, Texture>,
    vertices: Pool,
    indices: Pool,
    screen: Pool,
    smooth: Option<ID3D11SamplerState>,
    sharp: Option<ID3D11SamplerState>,
    /// Ekran kartının adı.
    pub name: String,
}

impl Gpu {
    pub fn new(window: HWND) -> Result<Self> {
        let mut gpu = Self::without_window()?;
        // SAFETY: `window` açık bir pencere; tanım yapısı çağrı boyunca yaşıyor.
        unsafe {
            let adapter = gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let factory: IDXGIFactory = adapter.GetParent()?;
            let description = DXGI_SWAP_CHAIN_DESC {
                BufferDesc: DXGI_MODE_DESC {
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    ..DXGI_MODE_DESC::default()
                },
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 1,
                OutputWindow: window,
                Windowed: true.into(),
                // Yeni "flip" türleri daha hızlı ama ondan sonra aynı pencereye işlemciyle
                // çizilemiyor; ayarı kapatınca pencereyi yeniden açmak gerekirdi. Bu tür, önceki
                // kareyi tamponda bırakıyor: yalnızca değişen yeri çizmek yetiyor.
                SwapEffect: DXGI_SWAP_EFFECT_SEQUENTIAL,
                Flags: 0,
            };
            factory.CreateSwapChain(&gpu.device, &description, &mut gpu.swap).ok()?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
        }
        Ok(gpu)
    }

    fn without_window() -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: işlevin imzası d3d11.h ile aynı, bütün göstericiler çağrı boyunca geçerli.
        unsafe {
            let create = GetProcAddress(system_library(w!("d3d11.dll"))?, s!("D3D11CreateDevice"));
            let create: PFN_D3D11_CREATE_DEVICE = std::mem::transmute(create);
            let create = create.ok_or_else(windows::core::Error::from_thread)?;
            // Tek thread'den çiziyoruz; sürücü kendine yardımcı thread'ler açmasın.
            let flags = D3D11_CREATE_DEVICE_SINGLETHREADED
                | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0];
            create(
                None.into(),
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                flags.0,
                levels.as_ptr(),
                levels.len() as u32,
                D3D11_SDK_VERSION,
                (&mut device).into(),
                std::ptr::null_mut(),
                (&mut context).into(),
            )
            .ok()?;
        }
        let device: ID3D11Device = device.ok_or_else(windows::core::Error::empty)?;
        let context: ID3D11DeviceContext = context.ok_or_else(windows::core::Error::empty)?;
        let mut gpu = Self {
            name: adapter_name(&device).unwrap_or_default(),
            device,
            context,
            swap: None,
            target: None,
            size: (0, 0),
            textures: HashMap::new(),
            vertices: Pool { buffer: None, bytes: 0, kind: D3D11_BIND_VERTEX_BUFFER },
            indices: Pool { buffer: None, bytes: 0, kind: D3D11_BIND_INDEX_BUFFER },
            screen: Pool { buffer: None, bytes: 0, kind: D3D11_BIND_CONSTANT_BUFFER },
            smooth: None,
            sharp: None,
        };
        gpu.set_up()?;
        Ok(gpu)
    }

    /// Kareden kareye değişmeyen her şey: programlar, karışım, örnekleyiciler.
    fn set_up(&mut self) -> Result<()> {
        // SAFETY: betimleme yapıları ve derlenmiş kod çağrılar boyunca yaşıyor.
        unsafe {
            let compiler = system_library(w!("d3dcompiler_47.dll"))?;
            let vertex_code = compile(compiler, s!("vs"), s!("vs_4_0"));
            let pixel_code = compile(compiler, s!("ps"), s!("ps_4_0"));
            // Derleyici bir daha gerekmeyecek, bellekte durmasın.
            FreeLibrary(compiler)?;
            let (vertex_code, pixel_code) = (vertex_code?, pixel_code?);

            let (mut vertex, mut pixel, mut layout) = (None, None, None);
            self.device.CreateVertexShader(&vertex_code, None, Some(&mut vertex))?;
            self.device.CreatePixelShader(&pixel_code, None, Some(&mut pixel))?;
            // egui'nin `Vertex` yapısının bellekteki düzeni.
            let field = |name: PCSTR, format: DXGI_FORMAT, offset: usize| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                Format: format,
                AlignedByteOffset: offset as u32,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..D3D11_INPUT_ELEMENT_DESC::default()
            };
            let fields = [
                field(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, std::mem::offset_of!(Vertex, pos)),
                field(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, std::mem::offset_of!(Vertex, uv)),
                field(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, std::mem::offset_of!(Vertex, color)),
            ];
            self.device.CreateInputLayout(&fields, &vertex_code, Some(&mut layout))?;

            // sonuç = üst + alt * (1 - alfa); `raster::blend` ile aynı.
            let mut blending = D3D11_BLEND_DESC::default();
            blending.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            self.device.CreateBlendState(&blending, Some(&mut blend))?;
            let shape = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                ScissorEnable: true.into(),
                ..D3D11_RASTERIZER_DESC::default()
            };
            let mut raster = None;
            self.device.CreateRasterizerState(&shape, Some(&mut raster))?;
            for (filter, sampler) in [
                (D3D11_FILTER_MIN_MAG_MIP_LINEAR, &mut self.smooth),
                (D3D11_FILTER_MIN_MAG_MIP_POINT, &mut self.sharp),
            ] {
                let description = D3D11_SAMPLER_DESC {
                    Filter: filter,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    ..D3D11_SAMPLER_DESC::default()
                };
                self.device.CreateSamplerState(&description, Some(sampler))?;
            }

            let context = &self.context;
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(&layout.ok_or_else(windows::core::Error::empty)?);
            context.VSSetShader(&vertex.ok_or_else(windows::core::Error::empty)?, None);
            context.PSSetShader(&pixel.ok_or_else(windows::core::Error::empty)?, None);
            context.OMSetBlendState(&blend.ok_or_else(windows::core::Error::empty)?, None, u32::MAX);
            context.RSSetState(&raster.ok_or_else(windows::core::Error::empty)?);
        }
        Ok(())
    }

    /// Bir resmin tamamını karta yükler.
    pub fn upload(&mut self, id: TextureId, image: &ColorImage, smooth: bool) -> Result<()> {
        let [width, height] = image.resolution();
        let description = D3D11_TEXTURE2D_DESC {
            Width: width as u32,
            Height: height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let pixels = D3D11_SUBRESOURCE_DATA {
            pSysMem: image.pixels().as_ptr().cast(),
            SysMemPitch: (width * size_of::<Color32>()) as u32,
            SysMemSlicePitch: 0,
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: `pixels`, `width * height` tane 4 baytlık rengi gösteriyor.
        unsafe {
            self.device.CreateTexture2D(&description, Some(&pixels), Some(&mut texture))?;
            let texture = texture.ok_or_else(windows::core::Error::empty)?;
            self.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            self.textures.insert(id, Texture { texture, view, smooth });
        }
        Ok(())
    }

    pub fn update_textures(&mut self, delta: &TexturesDelta) -> Result<()> {
        for (id, patches) in &delta.set {
            for patch in patches {
                let ImageData::Color(image) = &patch.image;
                let (Some([left, top]), Some(old)) = (patch.pos, self.textures.get(id)) else {
                    let smooth = patch.options.magnification == TextureFilter::Linear;
                    self.upload(*id, image, smooth)?;
                    continue;
                };
                let [width, height] = image.resolution();
                let area = D3D11_BOX {
                    left: left as u32,
                    top: top as u32,
                    front: 0,
                    right: (left + width) as u32,
                    bottom: (top + height) as u32,
                    back: 1,
                };
                let stride = (width * size_of::<Color32>()) as u32;
                let pixels = image.pixels().as_ptr().cast();
                // SAFETY: `pixels` bu alan kadar rengi gösteriyor, alan da dokunun içinde.
                unsafe {
                    self.context.UpdateSubresource(&old.texture, 0, Some(&area), pixels, stride, 0);
                }
            }
        }
        Ok(())
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    pub fn resize(&mut self, size: (u32, u32)) -> Result<()> {
        if self.size == size {
            return Ok(());
        }
        let Some(swap) = &self.swap else { return Ok(()) };
        // Boyut değişirken eski tamponu tutan kalmamalı.
        self.target = None;
        // SAFETY: tamponun tek kullanıcısı bir satır yukarıda bırakıldı.
        let buffer = unsafe {
            self.context.OMSetRenderTargets(None, None);
            swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT(0), DXGI_SWAP_CHAIN_FLAG(0))?;
            swap.GetBuffer::<ID3D11Texture2D>(0)?
        };
        self.draw_into(&buffer, size)
    }

    fn draw_into(&mut self, buffer: &ID3D11Texture2D, size: (u32, u32)) -> Result<()> {
        let mut target = None;
        // SAFETY: `buffer` bu aygıtın çizim hedefi olarak ayrılmış bir dokusu.
        unsafe { self.device.CreateRenderTargetView(buffer, None, Some(&mut target))? };
        self.target = target;
        self.size = size;
        Ok(())
    }

    /// Kareyi ekrana verir; önceki karenin yalnızca `areas` içini baştan çizer.
    pub fn paint(
        &mut self,
        areas: &[Area],
        background: Color32,
        scale: f32,
        primitives: &[ClippedPrimitive],
    ) -> Result<()> {
        let Some(target) = self.target.clone() else { return Ok(()) };
        let (mut vertices, mut indices) = (Vec::<Vertex>::new(), Vec::<u32>::new());
        // Bölgelerin zeminleri: her biri düz renkli bir dörtgen, dokunun beyaz köşesiyle.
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
                calls.push((clip, mesh.texture_id, mesh.indices.len() as u32, start, base));
                vertices.extend_from_slice(&mesh.vertices);
                indices.extend_from_slice(&mesh.indices);
            }
        }
        let screen = [self.size.0 as f32 / scale, self.size.1 as f32 / scale, 0.0, 0.0];
        self.vertices.fill(&self.device, &self.context, &vertices)?;
        self.indices.fill(&self.device, &self.context, &indices)?;
        self.screen.fill(&self.device, &self.context, &screen)?;

        let viewport = D3D11_VIEWPORT {
            Width: self.size.0 as f32,
            Height: self.size.1 as f32,
            MaxDepth: 1.0,
            ..D3D11_VIEWPORT::default()
        };
        let context = &self.context;
        // SAFETY: bağlanan her şey `self` içinde yaşıyor; sayılar az önce yüklenenlerle uyumlu.
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.RSSetViewports(Some(&[viewport]));
            context.VSSetConstantBuffers(0, Some(std::slice::from_ref(&self.screen.buffer)));
            let (stride, offset) = (size_of::<Vertex>() as u32, 0);
            context.IASetVertexBuffers(
                0,
                1,
                Some(&self.vertices.buffer),
                Some(&stride),
                Some(&offset),
            );
            context.IASetIndexBuffer(self.indices.buffer.as_ref(), DXGI_FORMAT_R32_UINT, 0);
            for (i, area) in areas.iter().enumerate() {
                let ground = (*area, TextureId::default(), 6, i as u32 * 6, 0);
                for (clip, texture, count, start, base) in std::iter::once(&ground).chain(&calls) {
                    let clip = clip.intersect(*area);
                    if clip.is_empty() {
                        continue;
                    }
                    let Some(texture) = self.textures.get(texture) else { continue };
                    let sampler = if texture.smooth { &self.smooth } else { &self.sharp };
                    let clip = RECT { left: clip.x0, top: clip.y0, right: clip.x1, bottom: clip.y1 };
                    context.RSSetScissorRects(Some(&[clip]));
                    context.PSSetShaderResources(0, Some(std::slice::from_ref(&texture.view)));
                    context.PSSetSamplers(0, Some(std::slice::from_ref(sampler)));
                    context.DrawIndexed(*count, *start, *base);
                }
            }
            match &self.swap {
                Some(swap) => swap.Present(0, DXGI_PRESENT(0)).ok(),
                None => Ok(()),
            }
        }
    }
}

impl Pool {
    fn fill<T: Copy>(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        items: &[T],
    ) -> Result<()> {
        let bytes = size_of_val(items);
        if bytes == 0 {
            return Ok(());
        }
        if self.buffer.is_none() || self.bytes < bytes {
            self.bytes = bytes.next_power_of_two();
            let description = D3D11_BUFFER_DESC {
                ByteWidth: self.bytes as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: self.kind.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..D3D11_BUFFER_DESC::default()
            };
            self.buffer = None;
            // SAFETY: betimleme çağrı boyunca yaşıyor.
            unsafe { device.CreateBuffer(&description, None, Some(&mut self.buffer))? };
        }
        let Some(buffer) = &self.buffer else { return Ok(()) };
        let mut place = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: tampon en az `bytes` uzunluğunda ve `Unmap`e kadar yalnızca bizim.
        unsafe {
            context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut place))?;
            std::ptr::copy_nonoverlapping(items.as_ptr().cast::<u8>(), place.pData.cast(), bytes);
            context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

/// Yalnızca Windows'un kendi klasöründen yükler; yanımıza bırakılmış bir dosyayı değil.
fn system_library(name: PCWSTR) -> Result<HMODULE> {
    // SAFETY: `name` sabit, sıfırla biten bir yazı.
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
}

/// # Safety
/// `compiler`, yüklenmiş `d3dcompiler_47.dll` olmalı.
unsafe fn compile(compiler: HMODULE, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors) = (None::<ID3DBlob>, None::<ID3DBlob>);
    // SAFETY: imza d3dcompiler.h ile aynı; dönen blok kopyalanana kadar `code` yaşıyor.
    unsafe {
        let compile: pD3DCompile = std::mem::transmute(GetProcAddress(compiler, s!("D3DCompile")));
        let compile = compile.ok_or_else(windows::core::Error::from_thread)?;
        compile(
            SHADER.as_ptr().cast::<c_void>(),
            SHADER.len(),
            PCSTR::null(),
            std::ptr::null(),
            None.into(),
            entry,
            target,
            0,
            0,
            (&mut code).into(),
            (&mut errors).into(),
        )
        .ok()?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        let bytes = code.GetBufferPointer().cast::<u8>();
        Ok(std::slice::from_raw_parts(bytes, code.GetBufferSize()).to_vec())
    }
}

fn adapter_name(device: &ID3D11Device) -> Result<String> {
    // SAFETY: aygıt açık; dönen yapı bize ait.
    let description = unsafe {
        let adapter: IDXGIAdapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        adapter.GetDesc()?.Description
    };
    let end = description.iter().position(|c| *c == 0).unwrap_or(description.len());
    Ok(String::from_utf16_lossy(&description[..end]).trim().to_owned())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    impl Gpu {
        /// Pencere yerine belleğe çizer.
        pub fn offscreen() -> Result<Self> {
            Self::without_window()
        }

        /// Pencerenin tamponu yerine geçecek boş bir doku açar.
        pub fn blank(&mut self, size: (u32, u32)) -> Result<ID3D11Texture2D> {
            let description = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..D3D11_TEXTURE2D_DESC::default()
            };
            let mut drawn = None;
            // SAFETY: betimleme çağrı boyunca yaşıyor.
            unsafe { self.device.CreateTexture2D(&description, None, Some(&mut drawn))? };
            let drawn = drawn.unwrap();
            self.draw_into(&drawn, size)?;
            Ok(drawn)
        }

        /// Çizileni `0x00RRGGBB` pikselleri olarak geri okur.
        pub fn read(&self, drawn: &ID3D11Texture2D) -> Result<Vec<u32>> {
            let (size, mut copy) = (self.size, None);
            let mut description = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: kopya, işlemcinin okuyabileceği aynı boyda bir doku; satırlar `RowPitch` arayla.
            unsafe {
                drawn.GetDesc(&mut description);
                description.Usage = D3D11_USAGE_STAGING;
                description.BindFlags = 0;
                description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                self.device.CreateTexture2D(&description, None, Some(&mut copy))?;
                let copy = copy.unwrap();
                self.context.CopyResource(&copy, drawn);
                let mut place = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut place))?;
                let mut pixels = Vec::new();
                for y in 0..size.1 as usize {
                    let row = place.pData.cast::<u8>().add(y * place.RowPitch as usize);
                    let row = std::slice::from_raw_parts(row, size.0 as usize * 4);
                    let pack = |p: &[u8; 4]| u32::from_be_bytes([0, p[0], p[1], p[2]]);
                    pixels.extend(row.as_chunks::<4>().0.iter().map(pack));
                }
                self.context.Unmap(&copy, 0);
                Ok(pixels)
            }
        }
    }
}
}

#[cfg(windows)]
pub use d3d11::Gpu;

#[cfg(target_os = "macos")]
mod metal {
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
}

#[cfg(target_os = "macos")]
pub use metal::Gpu;

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Gpu {
    pub name: String,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl Gpu {
    pub fn new(_window: crate::shell::NativeWindow) -> Result<Self, String> {
        Err("Bu platformda ekran kartı çizimi desteklenmiyor".into())
    }

    pub fn upload(&mut self, _id: egui::TextureId, _image: &egui::ColorImage, _smooth: bool) -> Result<(), String> {
        Ok(())
    }

    pub fn update_textures(&mut self, _delta: &egui::epaint::textures::TexturesDelta) -> Result<(), String> {
        Ok(())
    }

    pub fn free_textures(&mut self, _delta: &egui::epaint::textures::TexturesDelta) {}

    pub fn resize(&mut self, _size: (u32, u32)) -> Result<(), String> {
        Ok(())
    }

    pub fn paint(
        &mut self,
        _areas: &[crate::raster::Area],
        _background: egui::Color32,
        _scale: f32,
        _primitives: &[egui::ClippedPrimitive],
    ) -> Result<(), String> {
        Ok(())
    }
}
