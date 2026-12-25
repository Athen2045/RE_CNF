//! Barriers on a list of the compute type (`crate::queues::async_compute`):
//! D3D12 takes only the syncs, accesses and layouts a compute queue has
//! there, and a `Barrier` call with another keeps the list from closing.
//! The title's barriers on its compute lists are the console's, which name
//! graphics stages too, and the layer's own name any ([`crate::barriers`]).
//!
//! What a compute queue does not have is left out of an entry: its graphics
//! stages do no work on that queue, and work of the other queue is ordered
//! by the fences between the two. Where nothing is left of a side, or where
//! an access is left without a stage that makes it, the side is made wider,
//! never dropped: everything before, or everything after. A layout of the
//! direct queue's alone becomes the one either queue takes, so that a
//! texture is never left in a layout the graphics queue cannot use.
//!
//! The approach (one pass over the entries of a compute list) is Vodka's
//! (`crates/larp-gpu/src/barriers.rs`, `sanitize_compute_*`, local copy of
//! 2026-12, GPL-3.0-or-later); the rules here are written anew, and differ
//! in the two points above (Vodka drops a side with nothing left, and goes
//! to the compute queue's own layouts).

use super::{
    ACCESS_COMMON, ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_INDIRECT_ARGUMENT,
    ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, Global, LAYOUT_COMMON,
    LAYOUT_COPY_DEST, LAYOUT_COPY_SOURCE, LAYOUT_GENERIC_READ, LAYOUT_SHADER_RESOURCE,
    LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, SYNC_ALL, SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING,
    SYNC_COPY, SYNC_EXECUTE_INDIRECT, SYNC_NONE, Texture,
};

const ACCESS_CONSTANT_BUFFER: u32 = 0x2;
/// `D3D12_BARRIER_SYNC_NON_PIXEL_SHADING`.
const SYNC_NON_PIXEL_SHADING: u32 = 0x2000;

/// The syncs of a compute queue among those the title's and the layer's
/// barriers have (ALL goes alone).
const SYNCS: u32 = SYNC_COMPUTE_SHADING
    | SYNC_COPY
    | SYNC_EXECUTE_INDIRECT
    | SYNC_ALL_SHADING
    | SYNC_NON_PIXEL_SHADING;
/// The accesses, likewise.
const ACCESSES: u32 = ACCESS_CONSTANT_BUFFER
    | ACCESS_UNORDERED_ACCESS
    | ACCESS_SHADER_RESOURCE
    | ACCESS_INDIRECT_ARGUMENT
    | ACCESS_COPY_DEST
    | ACCESS_COPY_SOURCE;

/// The stages of `sync` a compute queue has; all where it has none of them.
fn sync_of(sync: u32) -> u32 {
    if sync == SYNC_NONE || sync & SYNC_ALL != 0 || sync & SYNCS == 0 {
        // (NONE stays NONE: the entry waits for nothing.)
        return if sync == SYNC_NONE {
            SYNC_NONE
        } else {
            SYNC_ALL
        };
    }
    sync & SYNCS
}

/// `sync` with a stage for each of `access`: one of the stages left out may
/// have been the one an access was named for.
fn staged(sync: u32, access: u32) -> u32 {
    if sync == SYNC_NONE || sync == SYNC_ALL {
        return sync;
    }
    let shading = SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING | SYNC_NON_PIXEL_SHADING;
    let mut sync = sync;
    let by_shaders = ACCESS_CONSTANT_BUFFER | ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
    if access & by_shaders != 0 && sync & shading == 0 {
        sync |= SYNC_COMPUTE_SHADING;
    }
    if access & (ACCESS_COPY_DEST | ACCESS_COPY_SOURCE) != 0 {
        sync |= SYNC_COPY;
    }
    if access & ACCESS_INDIRECT_ARGUMENT != 0 {
        sync |= SYNC_EXECUTE_INDIRECT;
    }
    sync
}

/// Whether each stage of `sync` makes one of `access` (the debug layer
/// refuses a stage named for no access of its own).
fn matched(sync: u32, access: u32) -> bool {
    let by_shaders = ACCESS_CONSTANT_BUFFER | ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
    let shading = SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING | SYNC_NON_PIXEL_SHADING;
    (sync & shading == 0 || access & by_shaders != 0)
        && (sync & SYNC_COPY == 0 || access & (ACCESS_COPY_DEST | ACCESS_COPY_SOURCE) != 0)
        && (sync & SYNC_EXECUTE_INDIRECT == 0 || access & ACCESS_INDIRECT_ARGUMENT != 0)
}

/// A global barrier as a compute list takes it.
pub(super) fn global(g: &Global) -> Global {
    let access = g.access.map(|a| a & ACCESSES);
    if access.contains(&0) || g.access.contains(&ACCESS_NO_ACCESS) {
        // Any access on one side goes with any on the other alone
        // (`Global::global_takes`).
        return Global {
            sync: g.sync.map(sync_of),
            access: [ACCESS_COMMON; 2],
        };
    }
    let kept = Global {
        sync: [0, 1].map(|i| staged(sync_of(g.sync[i]), access[i])),
        access,
    };
    let matched = (0..2).all(|i| matched(kept.sync[i], kept.access[i]));
    if matched && kept.global_takes() {
        kept
    } else {
        Global {
            access: [ACCESS_COMMON; 2],
            ..kept
        }
    }
}

/// The layout a compute list may name for `layout`: the direct queue's own
/// as the one both queues have, the graphics stages' as COMMON.
fn layout_of(layout: u32) -> u32 {
    match layout {
        LAYOUT_UNDEFINED
        | LAYOUT_COMMON
        | LAYOUT_GENERIC_READ
        | LAYOUT_UNORDERED_ACCESS
        | LAYOUT_SHADER_RESOURCE
        | LAYOUT_COPY_SOURCE
        | LAYOUT_COPY_DEST => layout,
        // DIRECT_QUEUE_GENERIC_READ, _UNORDERED_ACCESS, _SHADER_RESOURCE,
        // _COPY_SOURCE, _COPY_DEST (18 is its COMMON).
        19 => LAYOUT_GENERIC_READ,
        20 => LAYOUT_UNORDERED_ACCESS,
        21 => LAYOUT_SHADER_RESOURCE,
        22 => LAYOUT_COPY_SOURCE,
        23 => LAYOUT_COPY_DEST,
        _ => LAYOUT_COMMON,
    }
}

/// The accesses a layout allows on a compute queue.
fn allowed(layout: u32) -> u32 {
    match layout {
        // (No shader write: the debug layer refuses it there.)
        LAYOUT_COMMON => ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE | ACCESS_COPY_DEST,
        LAYOUT_GENERIC_READ => ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE,
        LAYOUT_UNORDERED_ACCESS => ACCESS_UNORDERED_ACCESS,
        LAYOUT_SHADER_RESOURCE => ACCESS_SHADER_RESOURCE,
        LAYOUT_COPY_SOURCE => ACCESS_COPY_SOURCE,
        LAYOUT_COPY_DEST => ACCESS_COPY_DEST,
        _ => 0,
    }
}

/// One side of a texture barrier: its sync, access and layout.
fn side(sync: u32, access: u32, layout: u32) -> (u32, u32, u32) {
    let to = layout_of(layout);
    if to == LAYOUT_UNDEFINED || sync == SYNC_NONE || access == ACCESS_NO_ACCESS {
        // (No access goes with any sync, and no sync with no access alone.)
        let none = to == LAYOUT_UNDEFINED || sync == SYNC_NONE;
        return (
            if none { SYNC_NONE } else { sync_of(sync) },
            ACCESS_NO_ACCESS,
            to,
        );
    }
    if access == ACCESS_COMMON {
        return (sync_of(sync), ACCESS_COMMON, to);
    }
    match access & allowed(to) {
        0 => (SYNC_ALL, ACCESS_COMMON, to),
        kept => {
            let sync = staged(sync_of(sync), kept);
            (
                sync,
                if matched(sync, kept) {
                    kept
                } else {
                    ACCESS_COMMON
                },
                to,
            )
        }
    }
}

/// A texture barrier as a compute list takes it.
pub(super) fn texture(t: &Texture) -> Texture {
    let [before, after] = [0, 1].map(|i| side(t.sync[i], t.access[i], t.layout[i]));
    if [before.2, after.2] != t.layout {
        said(t);
    }
    Texture {
        sync: [before.0, after.0],
        access: [before.1, after.1],
        layout: [before.2, after.2],
        ..*t
    }
}

/// A texture entry of a compute list names a layout only the direct queue
/// has: not expected of the title, as no compute queue takes a texture
/// there, and what the graphics queue left the texture in is then not what
/// the entry says. Said for the first few.
#[cold]
fn said(t: &Texture) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static SAID: AtomicU32 = AtomicU32::new(0);
    if SAID.fetch_add(1, Relaxed) < 8 {
        tracing::warn!(
            from = t.layout[0],
            to = t.layout[1],
            access = format_args!("{:#x} to {:#x}", t.access[0], t.access[1]),
            "compute queue: a barrier names a texture layout of the direct queue's; another is recorded (said 8 times)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barriers::{ACCESS_IMAGE, FULL, SYNC_IMAGE, WHOLE};

    fn bits(all: u32) -> impl Iterator<Item = u32> + Clone {
        (0..32).map(|b| 1 << b).filter(move |b| all & b != 0)
    }

    /// Every pair of the title's syncs and accesses, one or two bits each.
    fn sides(syncs: u32, accesses: u32) -> Vec<(u32, u32)> {
        let two = |all: u32| {
            let mut v: Vec<u32> = bits(all)
                .flat_map(|a| bits(all).map(move |b| a | b))
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let mut out = Vec::new();
        for s in two(syncs & !SYNC_ALL).into_iter().chain([SYNC_ALL]) {
            for a in two(accesses).into_iter().chain([ACCESS_COMMON]) {
                out.push((s, a));
            }
        }
        out
    }

    fn entry(sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) -> Texture {
        Texture {
            sync,
            access,
            layout,
            resource: std::ptr::null_mut(),
            sub: WHOLE,
            flags: 0,
        }
    }

    /// What a compute queue has is passed as it is.
    #[test]
    fn a_compute_barrier_stays() {
        let g = Global {
            sync: [
                SYNC_COMPUTE_SHADING,
                SYNC_COMPUTE_SHADING | SYNC_EXECUTE_INDIRECT,
            ],
            access: [
                ACCESS_UNORDERED_ACCESS,
                ACCESS_INDIRECT_ARGUMENT | ACCESS_SHADER_RESOURCE,
            ],
        };
        assert_eq!(global(&g), g);
        assert_eq!(global(&FULL), FULL);
        let t = texture(&entry(
            [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING | SYNC_COPY],
            [
                ACCESS_UNORDERED_ACCESS,
                ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE,
            ],
            [LAYOUT_UNORDERED_ACCESS, LAYOUT_GENERIC_READ],
        ));
        assert_eq!(
            t.sync,
            [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING | SYNC_COPY]
        );
        assert_eq!(
            t.access,
            [
                ACCESS_UNORDERED_ACCESS,
                ACCESS_SHADER_RESOURCE | ACCESS_COPY_SOURCE
            ]
        );
        assert_eq!(t.layout, [LAYOUT_UNORDERED_ACCESS, LAYOUT_GENERIC_READ]);
    }

    /// Whatever goes in, only a compute queue's values come out, and an
    /// entry that ordered something still does.
    #[test]
    fn no_barrier_is_lost_and_none_names_a_graphics_stage() {
        let sides = sides(SYNC_IMAGE, ACCESS_IMAGE);
        for &(s, a) in &sides {
            let other = (SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE);
            for g in [
                Global {
                    sync: [s, other.0],
                    access: [a, other.1],
                },
                Global {
                    sync: [other.0, s],
                    access: [other.1, a],
                },
            ] {
                let out = global(&g);
                assert!(out.global_takes(), "{g:?} -> {out:?}");
                for i in 0..2 {
                    assert_ne!(out.sync[i], SYNC_NONE, "{g:?} -> {out:?}");
                    assert_eq!(out.sync[i] & !(SYNCS | SYNC_ALL), 0, "{g:?} -> {out:?}");
                    assert_eq!(out.access[i] & !ACCESSES, 0, "{g:?} -> {out:?}");
                }
            }
            for layout in (0..=23).chain([LAYOUT_UNDEFINED]) {
                let (sync, access, to) = side(s, a, layout);
                assert!(to <= 8 || to == LAYOUT_UNDEFINED);
                assert_eq!(sync & !(SYNCS | SYNC_ALL), 0);
                if to != LAYOUT_UNDEFINED {
                    assert_ne!(sync, SYNC_NONE);
                    assert_eq!(access & !allowed(to), 0);
                } else {
                    assert_eq!((sync, access), (SYNC_NONE, ACCESS_NO_ACCESS));
                }
            }
        }
    }

    /// Every barrier the pass makes is taken by the host's compute lists,
    /// with the debug layer watching.
    #[test]
    #[ignore = "needs the GPU and Windows' graphics tools"]
    fn the_host_takes_every_barrier() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::*;
        use windows::core::Interface;
        // SAFETY: plain object creation on the NVIDIA adapter, and lists
        // recorded on one thread and never run.
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("the debug layer");
            debug.unwrap().EnableDebugLayer();
            let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter: IDXGIAdapter1 = (0..)
                .map_while(|i| factory.EnumAdapters1(i).ok())
                .find(|a| a.GetDesc1().unwrap().VendorId == 0x10DE)
                .expect("an NVIDIA card");
            let mut device: Option<ID3D12Device10> = None;
            D3D12CreateDevice(
                &adapter,
                windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1,
                &mut device,
            )
            .unwrap();
            let device = device.unwrap();
            let info: ID3D12InfoQueue = device.cast().unwrap();
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 64,
                Height: 64,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                    | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let mut target: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource3(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_BARRIER_LAYOUT_COMMON,
                    None,
                    None,
                    None,
                    &mut target,
                )
                .unwrap();
            let target = target.unwrap();
            let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList7 =
                device.CreateCommandList(0, kind, &allocator, None).unwrap();
            let clean = |what: &dyn std::fmt::Debug| {
                let closed = list.Close();
                let n = info.GetNumStoredMessages();
                if n > 0 || closed.is_err() {
                    let mut len = 0;
                    let _ = info.GetMessage(0, None, &mut len);
                    let mut room = vec![0u64; len.div_ceil(8).max(8)];
                    let at = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    let said = info
                        .GetMessage(0, Some(at), &mut len)
                        .map(|()| std::ffi::CStr::from_ptr((*at).pDescription.cast()).to_owned());
                    panic!("{what:?}: closed {closed:?}, {n} messages, {said:?}");
                }
                list.Reset(&allocator, None).unwrap();
            };
            clean(&"an empty list");
            let mut tried = 0;
            let sides = sides(SYNC_IMAGE, ACCESS_IMAGE);
            let mut seen = std::collections::HashSet::new();
            for &(s, a) in &sides {
                let to = (SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE);
                for g in [
                    Global {
                        sync: [s, to.0],
                        access: [a, to.1],
                    },
                    Global {
                        sync: [to.0, s],
                        access: [to.1, a],
                    },
                ] {
                    let out = global(&g);
                    if seen.insert((out.sync, out.access, [u32::MAX - 1; 2])) {
                        crate::barriers::record(&list, &[out], &[]);
                        clean(&(g, out));
                        tried += 1;
                    }
                }
                for layout in (0..=8).chain(18..=23) {
                    // From the common layout, which the texture is in, to it
                    // and back.
                    let common = (SYNC_ALL, ACCESS_COMMON, LAYOUT_COMMON);
                    let mut there =
                        texture(&entry([common.0, s], [common.1, a], [common.2, layout]));
                    let mut back =
                        texture(&entry([s, common.0], [a, common.1], [layout, common.2]));
                    there.resource = target.as_raw();
                    back.resource = target.as_raw();
                    if seen.insert((there.sync, there.access, there.layout)) {
                        crate::barriers::record(&list, &[], &[there]);
                        crate::barriers::record(&list, &[], &[back]);
                        clean(&(s, a, layout, there.sync, there.access, there.layout));
                        tried += 1;
                    }
                }
            }
            for wait in [
                crate::barriers::Wait::ClampAfter,
                crate::barriers::Wait::CopyBefore,
                crate::barriers::Wait::CopyBetween,
                crate::barriers::Wait::CopyAfter,
            ] {
                crate::barriers::record(&list, &[global(&wait.global())], &[]);
                clean(&wait.global());
            }
            println!(
                "{tried} barriers taken by {:?}",
                adapter.GetDesc1().unwrap().VendorId
            );
        }
    }
}
