//! The host's prebuild sizes, remembered by the shape of what they are for.
//!
//! The title asks for the sizes of every structure it is about to build,
//! and the layer asks again at the build; the same few shapes (a mesh's
//! counts and formats) come back every frame. D3D12's answer depends on the
//! inputs' type, flags, counts and formats, and on which of the addresses
//! are null, not on where they point: those make the key here.
//!
//! From larp-more-better 0.8.1 (`rt/opt.rs`, GPL-3.0-or-later), without its
//! clock of what was last asked for: a full table is emptied.
//! `LARP_RT_MEMO=0` asks the driver every time.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

/// Shapes kept: far more than a session has met.
const MOST: usize = 1 << 16;

type Sizes = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO;

static KNOWN: Mutex<Option<HashMap<Vec<u64>, [u64; 3]>>> = Mutex::new(None);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_RT_MEMO").map_or(true, |v| v.trim() != "0"))
}

/// The shape of `inputs`, whose geometries (for a bottom level) are
/// `geometries`, all of triangles.
fn shape(
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
) -> Vec<u64> {
    let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    let mut key = Vec::with_capacity(2 + 4 * geometries.len());
    key.push(pair(inputs.Type.0 as u32, inputs.Flags.0 as u32));
    if inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
        // SAFETY: a top level's inputs name instances.
        let none = unsafe { inputs.Anonymous.InstanceDescs } == 0;
        key.push(pair(inputs.NumDescs, u32::from(none)));
        return key;
    }
    key.push(pair(inputs.NumDescs, 0));
    for g in geometries {
        // SAFETY: the caller's geometries are triangles.
        let t = unsafe { g.Anonymous.Triangles };
        let null = |at: u64, bit: u32| u32::from(at == 0) << bit;
        let nulls =
            null(t.Transform3x4, 0) | null(t.IndexBuffer, 1) | null(t.VertexBuffer.StartAddress, 2);
        key.extend([
            pair(g.Flags.0 as u32, nulls),
            pair(t.IndexFormat.0 as u32, t.VertexFormat.0 as u32),
            pair(t.IndexCount, t.VertexCount),
            t.VertexBuffer.StrideInBytes,
        ]);
    }
    key
}

/// The sizes of a structure of `inputs` (whose geometries are `geometries`),
/// from `ask` the first time.
pub(super) fn sizes(
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    ask: impl FnOnce() -> Sizes,
) -> Sizes {
    if !on()
        || geometries
            .iter()
            .any(|g| g.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES)
    {
        return ask();
    }
    let key = shape(inputs, geometries);
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&[result, scratch, update]) = known().as_ref().and_then(|k| k.get(&key)) {
        return Sizes {
            ResultDataMaxSizeInBytes: result,
            ScratchDataSizeInBytes: scratch,
            UpdateScratchDataSizeInBytes: update,
        };
    }
    // Not under the lock: the driver may take long.
    let sizes = ask();
    let mut known = known();
    let known = known.get_or_insert_with(HashMap::new);
    if known.len() >= MOST {
        known.clear();
    }
    let words = [
        sizes.ResultDataMaxSizeInBytes,
        sizes.ScratchDataSizeInBytes,
        sizes.UpdateScratchDataSizeInBytes,
    ];
    known.insert(key, words);
    sizes
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
    };

    fn triangles(
        vertices_at: u64,
        indices_at: u64,
        vertices: u32,
    ) -> [D3D12_RAYTRACING_GEOMETRY_DESC; 1] {
        [D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: 90,
                    VertexCount: vertices,
                    IndexBuffer: indices_at,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: vertices_at,
                        StrideInBytes: 12,
                    },
                },
            },
        }]
    }

    #[test]
    fn a_shape_is_its_counts_and_formats_and_not_its_addresses() {
        let key = |g: &[D3D12_RAYTRACING_GEOMETRY_DESC], flags| {
            shape(&super::super::host_inputs(false, flags, 1, g, 0), g)
        };
        let first = key(&triangles(0x1000, 0x2000, 30), 2);
        assert_eq!(first, key(&triangles(0x9000, 0x7000, 30), 2));
        assert_ne!(first, key(&triangles(0x1000, 0, 30), 2));
        assert_ne!(first, key(&triangles(0x1000, 0x2000, 31), 2));
        assert_ne!(first, key(&triangles(0x1000, 0x2000, 30), 3));
        let top = |count, at| shape(&super::super::host_inputs(true, 0, count, &[], at), &[]);
        assert_eq!(top(4, 0x100), top(4, 0x200));
        assert_ne!(top(4, 0x100), top(5, 0x100));
    }
}
