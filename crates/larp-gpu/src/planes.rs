//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! Here the window's back buffer is the screen. It has the size of the
//! window's client area ([`back_size`]), so that the picture is scaled once,
//! here, and nothing after it (the present, frame generation) works on more
//! pixels than the screen shows. Every plane is drawn over all of it but for
//! the bars that keep the plane's shape ([`fitted`]), in the order the title
//! gives them, the first as it is and each later one blended over what is
//! there by its alpha. The blend takes the plane's colours as already
//! weighted by its alpha (one, one minus alpha): that is what blending
//! interface elements into a cleared target leaves in it.
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture, and the order under an HDR output mode, where `frame_end`
//! gives the interface first (the layer reports no such mode).
//!
//! `LARP_STRETCH=1` stretches the picture over the whole window, without
//! bars. `LARP_PRESENT_SIZE=title` gives the back buffer the size of the
//! title's largest plane, whatever the window's.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> plane : register(t0);
SamplerState stretch : register(s0);
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float4 texel(Corner c) : SV_Target {
    return plane.Sample(stretch, c.uv);
}
"#;

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format, blending or not
/// (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, bool, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let param = D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        };
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: 1,
            pParameters: &param,
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws into a target of `format`, blending over it
    /// (`blend`) or not.
    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, pipeline)) = made.iter().find(|m| (m.0, m.1) == (format.0, blend)) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, blend) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, blend, "present planes: no pipeline to draw one, it is not shown");
                None
            }
        };
        made.push((format.0, blend, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("texel"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Where a picture of `picture`'s shape lies in `size`: its left, top, width
/// and height in pixels, as large as fits and in the middle. All of `size`
/// where the shapes are within one percent of each other.
///
/// After larp-more-better 0.8.1 `aspect_viewport_for` (GPL-3.0-or-later),
/// which takes the window's shape for it instead of the target's.
fn fit(size: [u32; 2], picture: [u32; 2]) -> [u32; 4] {
    let all = [0, 0, size[0], size[1]];
    if size.contains(&0) || picture.contains(&0) {
        return all;
    }
    // Widths of the same height, compared in whole numbers.
    let (target, wanted) = (
        u64::from(size[0]) * u64::from(picture[1]),
        u64::from(picture[0]) * u64::from(size[1]),
    );
    if target.abs_diff(wanted) * 100 < wanted {
        return all;
    }
    let part =
        |of: u32, n: u64, d: u64| ((u64::from(of) * n + d / 2) / d).clamp(1, u64::from(of)) as u32;
    if target < wanted {
        let height = part(size[1], target, wanted);
        [0, (size[1] - height) / 2, size[0], height]
    } else {
        let width = part(size[0], wanted, target);
        [(size[0] - width) / 2, 0, width, size[1]]
    }
}

/// [`fit`], or all of `size` with `LARP_STRETCH=1`.
pub(crate) fn fitted(size: [u32; 2], picture: [u32; 2]) -> [u32; 4] {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    if *STRETCH.get_or_init(|| std::env::var("LARP_STRETCH").is_ok_and(|v| v.trim() == "1")) {
        return [0, 0, size[0], size[1]];
    }
    fit(size, picture)
}

/// The output size the title was given a display mode of its own for, not one
/// of its list (`apps/larp` hooks' `native_output`); set before it runs.
pub static NATIVE: OnceLock<(u32, u32)> = OnceLock::new();

/// The size of the picture shown last, for [`shown_area`].
static PICTURE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// The part of a client area of `client` pixels the picture lies in: left,
/// top, width, height. For the mouse, whose place in the picture the title
/// is told.
pub fn shown_area(client: [u32; 2]) -> [u32; 4] {
    fitted(client, [0, 1].map(|i| PICTURE[i].load(Ordering::Relaxed)))
}

/// What sizes the back buffer: the window's client area once it has had one
/// size for [`SETTLED`], so that a window being dragged larger does not have
/// the buffers made again at every frame.
struct Settling {
    seen: [u32; 2],
    since: std::time::Instant,
    used: Option<[u32; 2]>,
}

const SETTLED: std::time::Duration = std::time::Duration::from_millis(250);

impl Settling {
    /// The size to use now that the client area is `client` (`None` where it
    /// has none: minimised).
    fn next(&mut self, client: Option<[u32; 2]>, now: std::time::Instant) -> Option<[u32; 2]> {
        let Some(client) = client else {
            return self.used;
        };
        if client != self.seen {
            (self.seen, self.since) = (client, now);
        }
        if self.used.is_none() || now.duration_since(self.since) >= SETTLED {
            self.used = Some(self.seen);
        }
        self.used
    }
}

/// The size the window's back buffers are to have for a picture whose
/// largest plane is `title`: the client area's, else `title`.
pub(crate) fn back_size(title: [u32; 2]) -> [u32; 2] {
    PICTURE[0].store(title[0], Ordering::Relaxed);
    PICTURE[1].store(title[1], Ordering::Relaxed);
    static BY_TITLE: OnceLock<bool> = OnceLock::new();
    if *BY_TITLE
        .get_or_init(|| std::env::var("LARP_PRESENT_SIZE").is_ok_and(|v| v.trim() == "title"))
    {
        return title;
    }
    static STATE: Mutex<Option<Settling>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = state.get_or_insert(Settling {
        seen: [0, 0],
        since: now,
        used: None,
    });
    // Too small for a picture (and for frame generation): as minimised.
    let client = crate::host::shown_client().filter(|c| c[0] >= 128 && c[1] >= 128);
    state.next(client, now).unwrap_or(title)
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over `back` ([`fitted`]; the first plane blackens the bars): `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, format, blend) else { return false };
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % VIEWS;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: viewed,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (slot * pass.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) };
    let target = host.rtv(0, Some(back), None);
    // SAFETY: an open list; a slot of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device.CreateShaderResourceView(plane, Some(&view), cpu);
        crate::shows::wrote(cpu, Some(plane), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        let of = plane.GetDesc();
        let place = fitted(size, [of.Width as u32, of.Height]);
        if !blend && place != [0, 0, size[0], size[1]] {
            list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], None);
        }
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: place[0] as f32,
            TopLeftY: place[1] as f32,
            Width: place[2] as f32,
            Height: place[3] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape_in_the_window() {
        // The title's 16:9 on a 16:10 screen: pixel for pixel at 1080p.
        assert_eq!(fit([1920, 1200], [1920, 1080]), [0, 60, 1920, 1080]);
        assert_eq!(fit([1920, 1200], [3840, 2160]), [0, 60, 1920, 1080]);
        assert_eq!(fit([3440, 1440], [3840, 2160]), [440, 0, 2560, 1440]);
        assert_eq!(fit([2560, 1440], [1920, 1080]), [0, 0, 2560, 1440]);
        // Within a percent: no bars of a few pixels.
        assert_eq!(fit([1920, 1088], [1920, 1080]), [0, 0, 1920, 1088]);
        assert_eq!(fit([0, 1200], [1920, 1080]), [0, 0, 0, 1200]);
        assert_eq!(fit([1920, 1200], [0, 0]), [0, 0, 1920, 1200]);
    }

    #[test]
    fn the_back_buffers_follow_a_window_that_has_come_to_rest() {
        let start = std::time::Instant::now();
        let at = |ms: u64| start + std::time::Duration::from_millis(ms);
        let mut s = Settling {
            seen: [0, 0],
            since: start,
            used: None,
        };
        assert_eq!(s.next(None, at(0)), None);
        assert_eq!(s.next(Some([1920, 1107]), at(1)), Some([1920, 1107]));
        assert_eq!(s.next(Some([1920, 1150]), at(300)), Some([1920, 1107]));
        assert_eq!(s.next(Some([1920, 1200]), at(500)), Some([1920, 1107]));
        assert_eq!(s.next(Some([1920, 1200]), at(749)), Some([1920, 1107]));
        assert_eq!(s.next(Some([1920, 1200]), at(750)), Some([1920, 1200]));
        assert_eq!(s.next(None, at(9000)), Some([1920, 1200]));
    }
}
