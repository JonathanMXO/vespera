//! A painted picture blended over the back buffer by each pixel's alpha: one triangle whose pixel
//! shader reads the picture from an upload buffer (after Darner's see-through pass,
//! host/overlay.rs).
//!
//! A picture with a `ground` (the alpha of its background) is glass: the part of the frame under
//! it is copied to a buffer, brought down to a small grid and smoothed there by two compute
//! passes, and shows softened through the background. Only the picture's own rectangle is read,
//! and only while it shows. Every view is a root descriptor: no descriptor heap is touched.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::host::{Host, transition};

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=18, b0), SRV(t0), SRV(t1), UAV(u0)"
cbuffer Set : register(b0) {
    uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white;
    // Glass: the rectangle of the frame copied, its rows, its texels' layout, the small grid.
    uint from_x; uint from_y; uint from_w; uint from_h; uint from_pitch; uint texel;
    uint cell; uint grid_w; uint grid_h; float ground;
};
ByteAddressBuffer picture : register(t0);
ByteAddressBuffer softened : register(t1);
RWByteAddressBuffer grid : register(u0);
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};

// The frame's texel at p of the rectangle copied, in the buffer's own values.
float3 frame(uint2 p) {
    p = min(p, uint2(from_w, from_h) - 1);
    if (texel == 3) {
        uint2 v = picture.Load2(p.y * from_pitch + p.x * 8);
        return f16tof32(uint3(v.x & 0xffff, v.x >> 16, v.y & 0xffff));
    }
    uint v = picture.Load(p.y * from_pitch + p.x * 4);
    if (texel == 2) return float3(v & 1023, (v >> 10) & 1023, (v >> 20) & 1023) / 1023.0;
    float3 c = float3(v & 255, (v >> 8) & 255, (v >> 16) & 255) / 255.0;
    return texel == 1 ? c.bgr : c;
}

// Each cell of the grid: the mean of 25 texels spread over it.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void shrink(uint3 id : SV_DispatchThreadID) {
    if (id.x >= grid_w || id.y >= grid_h) return;
    float3 sum = 0;
    for (uint y = 0; y < 5; y++)
        for (uint x = 0; x < 5; x++)
            sum += frame(id.xy * cell + uint2(x, y) * cell / 5);
    grid.Store3((id.y * grid_w + id.x) * 12, asuint(sum / 25.0));
}

// The grid smoothed by 1 4 6 4 1 both ways.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void soften(uint3 id : SV_DispatchThreadID) {
    if (id.x >= grid_w || id.y >= grid_h) return;
    static const float w[5] = { 1, 4, 6, 4, 1 };
    float3 sum = 0;
    for (int y = -2; y <= 2; y++)
        for (int x = -2; x <= 2; x++) {
            uint2 p = uint2(clamp(int2(id.xy) + int2(x, y), int2(0, 0), int2(grid_w, grid_h) - 1));
            sum += asfloat(picture.Load3((p.y * grid_w + p.x) * 12)) * w[x + 2] * w[y + 2];
        }
    grid.Store3((id.y * grid_w + id.x) * 12, asuint(sum / 256.0));
}

[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}

// The picture's own pixel under `at`, in the buffer's values.
float4 painted(float2 at) {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at) - int2(left, top), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return c;
}

[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    return painted(at.xy);
}

float3 cell_at(int2 p) {
    uint2 q = uint2(clamp(p, int2(0, 0), int2(grid_w, grid_h) - 1));
    return asfloat(softened.Load3((q.y * grid_w + q.x) * 12));
}

[RootSignature(RS)]
float4 glass(float4 at : SV_Position) : SV_Target {
    float4 c = painted(at.xy);
    // Less solid than the background: the rounded edge, that much of the glass.
    float cover = saturate(c.a / ground);
    float2 g = (at.xy - float2(from_x, from_y)) / cell - 0.5;
    int2 i = int2(floor(g));
    float2 f = g - i;
    float3 behind = lerp(lerp(cell_at(i), cell_at(i + int2(1, 0)), f.x),
                         lerp(cell_at(i + int2(0, 1)), cell_at(i + int2(1, 1)), f.x), f.y);
    if (linear_light == 0 && pq == 0) {
        // Bright pictures held back, so that light text reads over a noon sky.
        float y = dot(behind, float3(0.2126, 0.7152, 0.0722));
        behind = max(lerp(y.xxx, behind, 1.15), 0.0) / (1.0 + 0.6 * y);
    }
    float3 o = lerp(behind, c.rgb, max(c.a, ground));
    // Under a step of eight bits: no bands in a smooth sky.
    float n = frac(52.9829189 * frac(dot(floor(at.xy), float2(0.06711056, 0.00583715))));
    if (linear_light == 0) o += (n - 0.5) / 255.0;
    return float4(o, cover);
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    vs: Vec<u8>,
    /// The plain picture's and the glass's.
    ps: [Vec<u8>; 2],
    shrink: ID3D12PipelineState,
    soften: ID3D12PipelineState,
    made: Mutex<Vec<((i32, bool), Option<ID3D12PipelineState>)>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() }
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let shade = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
        let glass = crate::host::compile(SOURCE, s!("glass"), s!("ps_5_1"))?;
        // SAFETY: the root signature is inside the pixel shader.
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &shade[..])? };
        let compute = |entry| -> windows::core::Result<ID3D12PipelineState> {
            let cs = crate::host::compile(SOURCE, entry, s!("cs_5_1"))?;
            // SAFETY: the description points at live data and never releases its pointer.
            unsafe {
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: code(&cs),
                    ..Default::default()
                })
            }
        };
        let (shrink, soften) = (compute(s!("shrink"))?, compute(s!("soften"))?);
        Ok(Pass { root, vs, ps: [shade, glass], shrink, soften, made: Mutex::default() })
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT, glass: bool) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == (format.0, glass)) {
            return p.clone();
        }
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        let p = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&self.vs),
                PS: code(&self.ps[usize::from(glass)]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, glass, "overlay: no blend pipeline for this format"))
        .ok();
        made.push(((format.0, glass), p.clone()));
        p
    }
}

fn pass(host: &Host) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        Pass::new(&host.device)
            .inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid"))
            .ok()
    })
    .as_ref()
}

/// The texel layout [`SOURCE`] reads a back buffer's copy by.
fn layout(format: DXGI_FORMAT) -> Option<u32> {
    [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
        .iter()
        .position(|&f| f == format)
        .map(|i| i as u32)
}

/// Whether a picture can be blended over a back buffer of `format`.
pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
    layout(format).is_some() && pass(host).is_some_and(|p| p.pipeline(&host.device, format, false).is_some())
}

/// What the frame under a picture goes through: its copy and the small grid twice. Kept between
/// presents by the picture's place, one set for each path a present is recorded on.
#[derive(Default)]
pub(super) struct Behind {
    buffers: Option<([ID3D12Resource; 3], [u64; 2])>,
}

/// The rectangle of the frame read for a picture at `at`, `size` (a little more on every side,
/// so that the softened edge has something to be made of), and the grid's cell and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Under {
    from: (u32, u32),
    size: (u32, u32),
    cell: u32,
    grid: (u32, u32),
}

impl Under {
    fn of(at: (u32, u32), size: (u32, u32), (width, height): (u32, u32)) -> Under {
        let cell = (height / 108).clamp(4, 32);
        let more = 2 * cell;
        let from = (at.0.saturating_sub(more), at.1.saturating_sub(more));
        let to = ((at.0 + size.0 + more).min(width), (at.1 + size.1 + more).min(height));
        let size = (to.0 - from.0, to.1 - from.1);
        Under { from, size, cell, grid: (size.0.div_ceil(cell), size.1.div_ceil(cell)) }
    }

    /// The copy's bytes a row and in all, and the grid's bytes.
    fn bytes(&self, texel: u32) -> (u64, [u64; 2]) {
        let pitch = (u64::from(self.size.0) * if texel == 3 { 8 } else { 4 })
            .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
        (pitch, [pitch * u64::from(self.size.1), u64::from(self.grid.0) * u64::from(self.grid.1) * 12])
    }
}

impl Behind {
    /// Buffers of at least `bytes`, made with room to spare (a panel's width changes with its
    /// figures).
    fn fit(&mut self, bytes: [u64; 2], make: impl Fn(u64) -> Option<ID3D12Resource>) -> Option<[ID3D12Resource; 3]> {
        if !self.buffers.as_ref().is_some_and(|(_, has)| has[0] >= bytes[0] && has[1] >= bytes[1]) {
            let room = [bytes[0].next_multiple_of(1 << 18), bytes[1].next_multiple_of(1 << 16)];
            self.buffers = Some(([make(room[0])?, make(room[1])?, make(room[1])?], room));
        }
        self.buffers.as_ref().map(|b| b.0.clone())
    }
}

/// What is drawn and where.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    pub(super) format: DXGI_FORMAT,
    pub(super) output: (u32, u32),
    /// RGBA rows `pitch` bytes apart, `size` pixels.
    pub(super) picture: &'a ID3D12Resource,
    pub(super) pitch: u32,
    pub(super) at: (u32, u32),
    pub(super) size: (u32, u32),
    /// The alpha of the picture's background: the frame under it is softened. 0: as it is.
    pub(super) ground: u8,
}

/// Records `s` blended over `back` (a copy destination, left so). Gives the buffers of the
/// layer's own the list uses besides the picture; none if nothing was recorded.
pub(super) fn draw(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    s: Shown,
    behind: &mut Behind,
) -> Option<Vec<ID3D12Resource>> {
    let rtv = host.rtv(0, Some(back), None);
    let hdr = (crate::hdr::hdr_active(), crate::hdr::paper_white());
    record(pass(host)?, &host.device, list, back, rtv, hdr, s, behind, |bytes| {
        host.uav_buffer(crate::hostmem::Pool::Textures, bytes)
    })
}

#[allow(clippy::too_many_arguments)]
fn record(
    pass: &Pass,
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
    (hdr, paper_white): (bool, f32),
    s: Shown,
    behind: &mut Behind,
    make: impl Fn(u64) -> Option<ID3D12Resource>,
) -> Option<Vec<ID3D12Resource>> {
    let texel = layout(s.format)?;
    let (width, height) = s.output;
    if s.at.0 >= width || s.at.1 >= height {
        return None;
    }
    let under = Under::of(s.at, s.size, s.output);
    let (from_pitch, bytes) = under.bytes(texel);
    // No glass without its buffers or its pipeline: the picture as it is.
    let glass = (s.ground > 0)
        .then(|| Some((pass.pipeline(device, s.format, true)?, behind.fit(bytes, make)?)))
        .flatten();
    let plain = if glass.is_none() { Some(pass.pipeline(device, s.format, false)?) } else { None };
    let linear = u32::from(s.format == DXGI_FORMAT_R16G16B16A16_FLOAT);
    let pq = u32::from(s.format == DXGI_FORMAT_R10G10B10A2_UNORM && hdr);
    let words: [u32; 18] = [
        s.at.0,
        s.at.1,
        s.pitch,
        linear,
        s.size.0.max(1),
        s.size.1.max(1),
        pq,
        paper_white.to_bits(),
        under.from.0,
        under.from.1,
        under.size.0,
        under.size.1,
        from_pitch as u32,
        texel,
        under.cell,
        under.grid.0,
        under.grid.1,
        (f32::from(s.ground) / 255.0).to_bits(),
    ];
    let rect = RECT {
        left: s.at.0 as i32,
        top: s.at.1 as i32,
        right: (s.at.0 + s.size.0).min(width) as i32,
        bottom: (s.at.1 + s.size.1).min(height) as i32,
    };
    // SAFETY: an open list; live resources; the pass outlives the list.
    unsafe {
        let mut state = D3D12_RESOURCE_STATE_COPY_DEST;
        if let Some((_, [copy, a, b])) = &glass {
            list.ResourceBarrier(&[transition(back, state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            state = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(copy),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: s.format,
                            Width: under.size.0,
                            Height: under.size.1,
                            Depth: 1,
                            RowPitch: from_pitch as u32,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX {
                left: under.from.0,
                top: under.from.1,
                front: 0,
                right: under.from.0 + under.size.0,
                bottom: under.from.1 + under.size.1,
                back: 1,
            };
            // (The buffers are in the common state at each list's start: a buffer goes back to
            // it when its list has run, and its first use in a list needs no barrier.)
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&part));
            let (read, write) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            list.ResourceBarrier(&[transition(copy, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
            list.SetComputeRootSignature(&pass.root);
            list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            let groups = (under.grid.0.div_ceil(8), under.grid.1.div_ceil(8));
            let step = |pipeline: &ID3D12PipelineState, from: &ID3D12Resource, to: &ID3D12Resource| {
                list.SetPipelineState(pipeline);
                list.SetComputeRootShaderResourceView(1, from.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(3, to.GetGPUVirtualAddress());
                list.Dispatch(groups.0, groups.1, 1);
            };
            step(&pass.shrink, copy, a);
            list.ResourceBarrier(&[transition(a, write, read)]);
            step(&pass.soften, a, b);
            list.ResourceBarrier(&[transition(b, write, read), transition(a, read, write)]);
            step(&pass.soften, b, a);
            list.ResourceBarrier(&[transition(a, write, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
        }
        list.ResourceBarrier(&[transition(back, state, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        list.SetGraphicsRootShaderResourceView(1, s.picture.GetGPUVirtualAddress());
        match (&glass, &plain) {
            (Some((pipeline, [_, a, _])), _) => {
                list.SetPipelineState(pipeline);
                list.SetGraphicsRootShaderResourceView(2, a.GetGPUVirtualAddress());
            }
            (None, Some(pipeline)) => list.SetPipelineState(pipeline),
            (None, None) => unreachable!("one of the two was made above"),
        }
        list.OMSetRenderTargets(1, Some(&rtv), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.RSSetScissorRects(&[rect]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
        list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
    }
    Some(glass.map_or_else(Vec::new, |(_, used)| used.to_vec()))
}

#[cfg(test)]
#[path = "blend_test.rs"]
mod tests;
