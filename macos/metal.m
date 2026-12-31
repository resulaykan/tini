// Native Apple Metal (CAMetalLayer) GPU çizici — egui üçgenlerini Apple Silicon GPU'da
// ekranın kendi yenileme hızında (60 / 120 / 165 Hz) sıfır kopya ile çizer.

#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/QuartzCore.h>
#include <math.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    int32_t x0;
    int32_t y0;
    int32_t x1;
    int32_t y1;
    uint64_t texture_id;
    uint32_t index_count;
    uint32_t index_start;
    int32_t base_vertex;
} TiniMetalDraw;

static NSString *const kMetalShaderSource =
    @"#include <metal_stdlib>\n"
     "using namespace metal;\n"
     "struct VertexIn {\n"
     "    float2 pos [[attribute(0)]];\n"
     "    float2 uv [[attribute(1)]];\n"
     "    uchar4 color [[attribute(2)]];\n"
     "};\n"
     "struct VertexOut {\n"
     "    float4 pos [[position]];\n"
     "    float2 uv;\n"
     "    float4 color;\n"
     "};\n"
     "vertex VertexOut tini_vs(VertexIn in [[stage_in]], constant float2 &screen [[buffer(1)]]) {\n"
     "    VertexOut out;\n"
     "    out.pos = float4(in.pos.x / screen.x * 2.0 - 1.0, 1.0 - in.pos.y / screen.y * 2.0, 0.0, 1.0);\n"
     "    out.uv = in.uv;\n"
     "    out.color = float4(in.color) / 255.0;\n"
     "    return out;\n"
     "}\n"
     "constant float ORDER[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };\n"
     "fragment float4 tini_ps(VertexOut in [[stage_in]], texture2d<float> img [[texture(0)]], sampler pick [[sampler(0)]]) {\n"
     "    uint2 cell = uint2(in.pos.xy) & 3;\n"
     "    float dither = ORDER[cell.y * 4 + cell.x] / 16.0 - 0.47;\n"
     "    return in.color * img.sample(pick, in.uv) + dither / 255.0;\n"
     "}\n";

@interface TiniMetalTex : NSObject
@property (nonatomic, strong) id<MTLTexture> texture;
@property (nonatomic, assign) BOOL smooth;
@end

@implementation TiniMetalTex
@end

#define TINI_METAL_SLOTS 3

@interface TiniMetalContext : NSObject {
    id<MTLBuffer> _vbuf[TINI_METAL_SLOTS];
    id<MTLBuffer> _ibuf[TINI_METAL_SLOTS];
    NSUInteger _vcap[TINI_METAL_SLOTS];
    NSUInteger _icap[TINI_METAL_SLOTS];
}
@property (nonatomic, weak) NSView *view;
@property (nonatomic, strong) id<MTLDevice> device;
@property (nonatomic, strong) id<MTLCommandQueue> queue;
@property (nonatomic, strong) CAMetalLayer *layer;
@property (nonatomic, strong) id<MTLRenderPipelineState> pipeline;
@property (nonatomic, strong) id<MTLSamplerState> smoothSampler;
@property (nonatomic, strong) id<MTLSamplerState> sharpSampler;
@property (nonatomic, strong) id<MTLTexture> backing;
@property (nonatomic, assign) uint32_t width;
@property (nonatomic, assign) uint32_t height;
@property (nonatomic, assign) BOOL backingCleared;
@property (nonatomic, strong) NSMutableDictionary<NSNumber *, TiniMetalTex *> *textures;
@property (nonatomic, strong) dispatch_semaphore_t inFlight;
@property (nonatomic, assign) NSUInteger slot;
@end

@implementation TiniMetalContext

- (id<MTLBuffer>)vertexBufferAt:(NSUInteger)idx need:(NSUInteger)bytes {
    if (bytes == 0) bytes = 64;
    if (!_vbuf[idx] || _vcap[idx] < bytes) {
        NSUInteger cap = 4096;
        while (cap < bytes) cap *= 2;
        _vbuf[idx] = [self.device newBufferWithLength:cap options:MTLResourceStorageModeShared];
        _vcap[idx] = _vbuf[idx] ? cap : 0;
    }
    return _vbuf[idx];
}

- (id<MTLBuffer>)indexBufferAt:(NSUInteger)idx need:(NSUInteger)bytes {
    if (bytes == 0) bytes = 64;
    if (!_ibuf[idx] || _icap[idx] < bytes) {
        NSUInteger cap = 4096;
        while (cap < bytes) cap *= 2;
        _ibuf[idx] = [self.device newBufferWithLength:cap options:MTLResourceStorageModeShared];
        _icap[idx] = _ibuf[idx] ? cap : 0;
    }
    return _ibuf[idx];
}

- (void)syncLayerGeometry {
    NSView *v = self.view;
    if (!v || !self.layer) return;
    CGFloat scale = v.window ? v.window.backingScaleFactor : 2.0;
    if (scale <= 0.0) scale = 2.0;
    CGRect bounds = v.layer ? v.layer.bounds : v.bounds;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.contentsScale = scale;
    if (!CGRectEqualToRect(self.layer.frame, bounds)) {
        self.layer.frame = bounds;
    }
    [CATransaction commit];
}

@end

void *tini_macos_metal_new(void *ns_view_ptr, char *name_buf, size_t name_cap, char *err_buf, size_t err_cap) {
    @autoreleasepool {
        void (^write_str)(char *, size_t, NSString *) = ^(char *buf, size_t cap, NSString *s) {
            if (!buf || cap == 0) return;
            const char *utf8 = s ? s.UTF8String : "";
            strncpy(buf, utf8, cap - 1);
            buf[cap - 1] = '\0';
        };

        NSView *view = (__bridge NSView *)ns_view_ptr;
        if (!view) {
            write_str(err_buf, err_cap, @"Pencere görünümü bulunamadı");
            return NULL;
        }
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) {
            write_str(err_buf, err_cap, @"Metal destekli ekran kartı bulunamadı");
            return NULL;
        }
        id<MTLCommandQueue> queue = [device newCommandQueue];
        if (!queue) {
            write_str(err_buf, err_cap, @"Metal komut kuyruğu açılamadı");
            return NULL;
        }

        NSError *err = nil;
        id<MTLLibrary> library = [device newLibraryWithSource:kMetalShaderSource options:nil error:&err];
        if (!library) {
            write_str(err_buf, err_cap, err ? err.localizedDescription : @"Metal gölgelendirici derlenemedi");
            return NULL;
        }
        id<MTLFunction> vs = [library newFunctionWithName:@"tini_vs"];
        id<MTLFunction> ps = [library newFunctionWithName:@"tini_ps"];

        MTLVertexDescriptor *vd = [[MTLVertexDescriptor alloc] init];
        vd.attributes[0].format = MTLVertexFormatFloat2;
        vd.attributes[0].offset = 0;
        vd.attributes[0].bufferIndex = 0;
        vd.attributes[1].format = MTLVertexFormatFloat2;
        vd.attributes[1].offset = 8;
        vd.attributes[1].bufferIndex = 0;
        vd.attributes[2].format = MTLVertexFormatUChar4;
        vd.attributes[2].offset = 16;
        vd.attributes[2].bufferIndex = 0;
        vd.layouts[0].stride = 20;
        vd.layouts[0].stepFunction = MTLVertexStepFunctionPerVertex;

        MTLRenderPipelineDescriptor *pd = [[MTLRenderPipelineDescriptor alloc] init];
        pd.vertexFunction = vs;
        pd.fragmentFunction = ps;
        pd.vertexDescriptor = vd;
        pd.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
        pd.colorAttachments[0].blendingEnabled = YES;
        pd.colorAttachments[0].sourceRGBBlendFactor = MTLBlendFactorOne;
        pd.colorAttachments[0].destinationRGBBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
        pd.colorAttachments[0].rgbBlendOperation = MTLBlendOperationAdd;
        pd.colorAttachments[0].sourceAlphaBlendFactor = MTLBlendFactorOne;
        pd.colorAttachments[0].destinationAlphaBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
        pd.colorAttachments[0].alphaBlendOperation = MTLBlendOperationAdd;

        id<MTLRenderPipelineState> pipeline = [device newRenderPipelineStateWithDescriptor:pd error:&err];
        if (!pipeline) {
            write_str(err_buf, err_cap, err ? err.localizedDescription : @"Metal boru hattı kurulamadı");
            return NULL;
        }

        MTLSamplerDescriptor *sdSmooth = [[MTLSamplerDescriptor alloc] init];
        sdSmooth.minFilter = MTLSamplerMinMagFilterLinear;
        sdSmooth.magFilter = MTLSamplerMinMagFilterLinear;
        sdSmooth.sAddressMode = MTLSamplerAddressModeClampToEdge;
        sdSmooth.tAddressMode = MTLSamplerAddressModeClampToEdge;
        id<MTLSamplerState> smoothSampler = [device newSamplerStateWithDescriptor:sdSmooth];

        MTLSamplerDescriptor *sdSharp = [[MTLSamplerDescriptor alloc] init];
        sdSharp.minFilter = MTLSamplerMinMagFilterNearest;
        sdSharp.magFilter = MTLSamplerMinMagFilterNearest;
        sdSharp.sAddressMode = MTLSamplerAddressModeClampToEdge;
        sdSharp.tAddressMode = MTLSamplerAddressModeClampToEdge;
        id<MTLSamplerState> sharpSampler = [device newSamplerStateWithDescriptor:sdSharp];

        view.wantsLayer = YES;
        // Görünümün kendi resmine ihtiyacımız yok; yoksa macOS pencere boyunda boş bir tane daha tutuyor.
        view.layerContentsRedrawPolicy = NSViewLayerContentsRedrawNever;
        view.layer.contents = nil;
        CAMetalLayer *layer = [CAMetalLayer layer];
        layer.device = device;
        layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
        layer.framebufferOnly = NO;
        layer.opaque = YES;
        layer.presentsWithTransaction = NO;
        layer.displaySyncEnabled = YES;
        CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (srgb) {
            layer.colorspace = srgb;
            CGColorSpaceRelease(srgb);
        }
        layer.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        layer.frame = view.layer.bounds;
        layer.contentsScale = view.window ? view.window.backingScaleFactor : 2.0;
        // Video (AVPlayerLayer) alt görünümünün hep üstte kalması için 0. sıraya yerleştirilir.
        [view.layer insertSublayer:layer atIndex:0];
        [CATransaction commit];

        TiniMetalContext *ctx = [[TiniMetalContext alloc] init];
        ctx.view = view;
        ctx.device = device;
        ctx.queue = queue;
        ctx.layer = layer;
        ctx.pipeline = pipeline;
        ctx.smoothSampler = smoothSampler;
        ctx.sharpSampler = sharpSampler;
        ctx.textures = [NSMutableDictionary dictionary];
        ctx.inFlight = dispatch_semaphore_create(TINI_METAL_SLOTS);
        ctx.slot = 0;

        write_str(name_buf, name_cap, device.name ?: @"Apple Metal");
        return (__bridge_retained void *)ctx;
    }
}

void tini_macos_metal_free(void *raw) {
    if (!raw) return;
    @autoreleasepool {
        TiniMetalContext *ctx = CFBridgingRelease(raw);
        // Uçuşta komut varsa güvenle bitsin. Aldıklarımızı geri veriyoruz: sayacı eksik kalan bir
        // semafor silinirken macOS uygulamayı çökertiyor.
        int held = 0;
        while (held < TINI_METAL_SLOTS
               && dispatch_semaphore_wait(ctx.inFlight, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(200 * NSEC_PER_MSEC))) == 0) {
            held++;
        }
        while (held-- > 0) dispatch_semaphore_signal(ctx.inFlight);
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        [ctx.layer removeFromSuperlayer];
        [CATransaction commit];
        [ctx.textures removeAllObjects];
        ctx.backing = nil;
        ctx.layer = nil;
    }
}

int32_t tini_macos_metal_resize(void *raw, uint32_t width, uint32_t height) {
    if (!raw || width == 0 || height == 0) return 0;
    @autoreleasepool {
        TiniMetalContext *ctx = (__bridge TiniMetalContext *)raw;
        [ctx syncLayerGeometry];
        if (ctx.width == width && ctx.height == height && ctx.backing != nil) {
            return 0;
        }
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                      width:width
                                                                                     height:height
                                                                                  mipmapped:NO];
        td.storageMode = MTLStorageModePrivate;
        td.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        id<MTLTexture> backing = [ctx.device newTextureWithDescriptor:td];
        if (!backing) return -1;

        ctx.backing = backing;
        ctx.width = width;
        ctx.height = height;
        ctx.backingCleared = NO;
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        ctx.layer.drawableSize = CGSizeMake((CGFloat)width, (CGFloat)height);
        [CATransaction commit];
        return 0;
    }
}

int32_t tini_macos_metal_texture_set(void *raw, uint64_t tex_id, uint32_t width, uint32_t height,
                                     const uint8_t *rgba, int32_t smooth) {
    if (!raw || !rgba || width == 0 || height == 0) return -1;
    @autoreleasepool {
        TiniMetalContext *ctx = (__bridge TiniMetalContext *)raw;
        MTLTextureDescriptor *td = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                                                      width:width
                                                                                     height:height
                                                                                  mipmapped:NO];
        td.storageMode = MTLStorageModeShared;
        td.usage = MTLTextureUsageShaderRead;
        id<MTLTexture> tex = [ctx.device newTextureWithDescriptor:td];
        if (!tex) return -1;
        [tex replaceRegion:MTLRegionMake2D(0, 0, width, height)
               mipmapLevel:0
                 withBytes:rgba
               bytesPerRow:(NSUInteger)width * 4];
        TiniMetalTex *entry = [[TiniMetalTex alloc] init];
        entry.texture = tex;
        entry.smooth = (smooth != 0);
        ctx.textures[@(tex_id)] = entry;
        return 0;
    }
}

int32_t tini_macos_metal_texture_patch(void *raw, uint64_t tex_id, uint32_t x, uint32_t y,
                                       uint32_t width, uint32_t height, const uint8_t *rgba) {
    if (!raw || !rgba || width == 0 || height == 0) return -1;
    @autoreleasepool {
        TiniMetalContext *ctx = (__bridge TiniMetalContext *)raw;
        TiniMetalTex *entry = ctx.textures[@(tex_id)];
        if (!entry || !entry.texture) return -1;
        [entry.texture replaceRegion:MTLRegionMake2D(x, y, width, height)
                         mipmapLevel:0
                           withBytes:rgba
                         bytesPerRow:(NSUInteger)width * 4];
        return 0;
    }
}

void tini_macos_metal_texture_free(void *raw, uint64_t tex_id) {
    if (!raw) return;
    @autoreleasepool {
        TiniMetalContext *ctx = (__bridge TiniMetalContext *)raw;
        [ctx.textures removeObjectForKey:@(tex_id)];
    }
}

// 0: çizildi, 1: ekran kartı yetişemedi ve kare atlandı, -1: hata.
int32_t tini_macos_metal_paint(void *raw,
                               float bg_r, float bg_g, float bg_b, float bg_a,
                               float screen_w, float screen_h,
                               const void *vertices, size_t vertex_bytes,
                               const uint32_t *indices, size_t index_count,
                               const TiniMetalDraw *draws, size_t draw_count) {
    if (!raw) return -1;
    @autoreleasepool {
        TiniMetalContext *ctx = (__bridge TiniMetalContext *)raw;
        if (!ctx.backing || ctx.width == 0 || ctx.height == 0) return 0;
        [ctx syncLayerGeometry];

        if (dispatch_semaphore_wait(ctx.inFlight, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(50 * NSEC_PER_MSEC))) != 0) {
            return 1;
        }

        id<CAMetalDrawable> drawable = [ctx.layer nextDrawable];
        if (!drawable) {
            dispatch_semaphore_signal(ctx.inFlight);
            return 1;
        }

        NSUInteger slot = ctx.slot;
        ctx.slot = (ctx.slot + 1) % TINI_METAL_SLOTS;

        id<MTLBuffer> vbuf = [ctx vertexBufferAt:slot need:vertex_bytes];
        id<MTLBuffer> ibuf = [ctx indexBufferAt:slot need:index_count * sizeof(uint32_t)];
        if (!vbuf || !ibuf) {
            dispatch_semaphore_signal(ctx.inFlight);
            return -1;
        }
        if (vertex_bytes > 0 && vertices) {
            memcpy(vbuf.contents, vertices, vertex_bytes);
        }
        if (index_count > 0 && indices) {
            memcpy(ibuf.contents, indices, index_count * sizeof(uint32_t));
        }

        id<MTLCommandBuffer> cmd = [ctx.queue commandBuffer];
        dispatch_semaphore_t sem = ctx.inFlight;
        [cmd addCompletedHandler:^(id<MTLCommandBuffer> _Nonnull cb) {
            (void)cb;
            dispatch_semaphore_signal(sem);
        }];

        MTLRenderPassDescriptor *rpd = [MTLRenderPassDescriptor renderPassDescriptor];
        rpd.colorAttachments[0].texture = ctx.backing;
        rpd.colorAttachments[0].loadAction = ctx.backingCleared ? MTLLoadActionLoad : MTLLoadActionClear;
        rpd.colorAttachments[0].clearColor = MTLClearColorMake(bg_r, bg_g, bg_b, bg_a);
        rpd.colorAttachments[0].storeAction = MTLStoreActionStore;
        ctx.backingCleared = YES;

        id<MTLRenderCommandEncoder> enc = [cmd renderCommandEncoderWithDescriptor:rpd];
        if (enc) {
            MTLViewport vp = { 0.0, 0.0, (double)ctx.width, (double)ctx.height, 0.0, 1.0 };
            [enc setViewport:vp];
            [enc setRenderPipelineState:ctx.pipeline];
            [enc setVertexBuffer:vbuf offset:0 atIndex:0];
            float screen[2] = { screen_w, screen_h };
            [enc setVertexBytes:screen length:sizeof(screen) atIndex:1];

            uint64_t lastTex = UINT64_MAX;
            int lastSmooth = -1;
            for (size_t i = 0; i < draw_count; i++) {
                TiniMetalDraw d = draws[i];
                int32_t x0 = d.x0 < 0 ? 0 : d.x0;
                int32_t y0 = d.y0 < 0 ? 0 : d.y0;
                int32_t x1 = d.x1 > (int32_t)ctx.width ? (int32_t)ctx.width : d.x1;
                int32_t y1 = d.y1 > (int32_t)ctx.height ? (int32_t)ctx.height : d.y1;
                if (x1 <= x0 || y1 <= y0 || d.index_count == 0) continue;

                TiniMetalTex *entry = ctx.textures[@(d.texture_id)];
                if (!entry || !entry.texture) continue;

                MTLScissorRect sc = {
                    (NSUInteger)x0,
                    (NSUInteger)y0,
                    (NSUInteger)(x1 - x0),
                    (NSUInteger)(y1 - y0),
                };
                [enc setScissorRect:sc];

                if (d.texture_id != lastTex) {
                    [enc setFragmentTexture:entry.texture atIndex:0];
                    lastTex = d.texture_id;
                }
                int wantSmooth = entry.smooth ? 1 : 0;
                if (wantSmooth != lastSmooth) {
                    [enc setFragmentSamplerState:(entry.smooth ? ctx.smoothSampler : ctx.sharpSampler) atIndex:0];
                    lastSmooth = wantSmooth;
                }

                [enc drawIndexedPrimitives:MTLPrimitiveTypeTriangle
                                indexCount:(NSUInteger)d.index_count
                                 indexType:MTLIndexTypeUInt32
                               indexBuffer:ibuf
                         indexBufferOffset:(NSUInteger)d.index_start * sizeof(uint32_t)
                             instanceCount:1
                                baseVertex:(NSInteger)d.base_vertex
                              baseInstance:0];
            }
            [enc endEncoding];
        }

        id<MTLTexture> dst = drawable.texture;
        NSUInteger copyW = ctx.width < dst.width ? ctx.width : dst.width;
        NSUInteger copyH = ctx.height < dst.height ? ctx.height : dst.height;
        if (copyW > 0 && copyH > 0) {
            id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
            [blit copyFromTexture:ctx.backing
                      sourceSlice:0
                      sourceLevel:0
                     sourceOrigin:MTLOriginMake(0, 0, 0)
                       sourceSize:MTLSizeMake(copyW, copyH, 1)
                        toTexture:dst
                 destinationSlice:0
                 destinationLevel:0
                destinationOrigin:MTLOriginMake(0, 0, 0)];
            [blit endEncoding];
        }

        [cmd presentDrawable:drawable];
        [cmd commit];
        return 0;
    }
}

// VRR / ProMotion ekranlarda winit bazen 60 Hz dönebilir; NSScreen gerçek tavan Hz'i verir.
int32_t tini_macos_screen_max_fps(void *ns_view_ptr) {
    @autoreleasepool {
        NSView *view = (__bridge NSView *)ns_view_ptr;
        NSScreen *screen = view.window.screen ?: [NSScreen mainScreen];
        if (!screen) return 60;
        NSInteger fps = screen.maximumFramesPerSecond;
        return fps >= 30 ? (int32_t)fps : 60;
    }
}
