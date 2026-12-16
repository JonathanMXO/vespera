//! Hardware checks (ignored; run by hand on the discrete card) for what the
//! layer's PC-memory tiers rest on: a reserved buffer's tiles mapped into a
//! heap in the PC's memory read back what was written (`crate::sparse`'s
//! geometry moved off the card), and a texture copied into a buffer in the
//! PC's memory and back is bit-identical (`crate::mips`' kept textures
//! parked there). With the debug layer on, no error message may come.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

const MB: u64 = 1 << 20;

/// The first high-performance hardware adapter's device, with the debug
/// layer (`D3D12CreateDevice(None)` is the iGPU on a hybrid laptop).
fn discrete_device() -> (ID3D12Device, String) {
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        if D3D12GetDebugInterface(&mut debug).is_ok()
            && let Some(d) = debug
        {
            d.EnableDebugLayer();
        }
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter1 =
            factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).unwrap();
        let desc = adapter.GetDesc1().unwrap();
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        (device.unwrap(), name)
    }
}

fn errors(device: &ID3D12Device) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let Ok(q) = device.cast::<ID3D12InfoQueue>() else { return out };
        for i in 0..q.GetNumStoredMessages() {
            let mut len = 0usize;
            let _ = q.GetMessage(i, None, &mut len);
            let mut buf = vec![0u8; len];
            let msg = buf.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if q.GetMessage(i, Some(msg), &mut len).is_ok() {
                let m = &*msg;
                if m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                    out.push(std::ffi::CStr::from_ptr(m.pDescription.cast()).to_string_lossy().into_owned());
                }
            }
        }
    }
    out
}

use windows::core::Interface;

fn heap(device: &ID3D12Device, size: u64, page: D3D12_CPU_PAGE_PROPERTY, pool: D3D12_MEMORY_POOL, flags: D3D12_HEAP_FLAGS) -> windows::core::Result<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: page,
            MemoryPoolPreference: pool,
            ..Default::default()
        },
        Alignment: 0,
        Flags: flags,
    };
    let mut h: Option<ID3D12Heap> = None;
    unsafe { device.CreateHeap(&desc, &mut h) }?;
    Ok(h.unwrap())
}

fn buffer_desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: width,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

fn committed(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, width: u64, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let mut r: Option<ID3D12Resource> = None;
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc(width),
                state,
                None,
                &mut r,
            )
            .unwrap();
    }
    r.unwrap()
}

struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    fence: ID3D12Fence,
    value: u64,
}

impl Gpu {
    fn new(device: ID3D12Device) -> Gpu {
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            Gpu { device, queue, alloc, fence, value: 0 }
        }
    }

    fn run(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        unsafe {
            self.alloc.Reset().unwrap();
            let list: ID3D12GraphicsCommandList =
                self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &self.alloc, None).unwrap();
            record(&list);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.wait();
        }
    }

    fn wait(&mut self) {
        unsafe {
            self.value += 1;
            self.queue.Signal(&self.fence, self.value).unwrap();
            let ev = CreateEventW(None, false, false, None).unwrap();
            self.fence.SetEventOnCompletion(self.value, ev).unwrap();
            WaitForSingleObject(ev, INFINITE);
        }
    }
}

fn fill(upload: &ID3D12Resource, len: usize, seed: u32) {
    unsafe {
        let mut p = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut p)).unwrap();
        let s = std::slice::from_raw_parts_mut(p.cast::<u32>(), len / 4);
        for (i, v) in s.iter_mut().enumerate() {
            *v = (i as u32).wrapping_mul(2_654_435_761).wrapping_add(seed);
        }
        upload.Unmap(0, None);
    }
}

fn read(readback: &ID3D12Resource, len: usize) -> Vec<u8> {
    unsafe {
        let mut p = std::ptr::null_mut();
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut p)).unwrap();
        let v = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
        readback.Unmap(0, None);
        v
    }
}

/// A reserved buffer's tiles in a heap in the PC's memory (CPU page not
/// available, and write-back) take a copy and give it back.
#[test]
#[ignore = "hardware: the discrete card"]
fn reserved_tiles_in_pc_memory_hold_their_bytes() {
    let (device, name) = discrete_device();
    let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    unsafe {
        device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut opts).cast(), size_of_val(&opts) as u32)
            .unwrap();
    }
    eprintln!("{name}: tiled tier {}", opts.TiledResourcesTier.0);
    let len = 8 * MB;
    let tiles = (len / 65_536) as u32;
    let mut gpu = Gpu::new(device.clone());
    for (label, page) in [("not available", D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE), ("write-back", D3D12_CPU_PAGE_PROPERTY_WRITE_BACK)] {
        let h = match heap(&device, len, page, D3D12_MEMORY_POOL_L0, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("{label}: no heap: {e}");
                continue;
            }
        };
        let mut reserved: Option<ID3D12Resource> = None;
        unsafe {
            device
                .CreateReservedResource(&buffer_desc(len), D3D12_RESOURCE_STATE_COMMON, None, &mut reserved)
                .unwrap();
        }
        let reserved = reserved.unwrap();
        unsafe {
            let start = D3D12_TILED_RESOURCE_COORDINATE::default();
            let size = D3D12_TILE_REGION_SIZE { NumTiles: tiles, ..Default::default() };
            let flags = D3D12_TILE_RANGE_FLAG_NONE;
            let offset = 0u32;
            let count = tiles;
            gpu.queue.UpdateTileMappings(
                &reserved, 1, Some(&start), Some(&size), &h, 1, Some(&flags), Some(&offset), Some(&count),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
        let upload = committed(&device, D3D12_HEAP_TYPE_UPLOAD, len, D3D12_RESOURCE_STATE_GENERIC_READ);
        let back = committed(&device, D3D12_HEAP_TYPE_READBACK, len, D3D12_RESOURCE_STATE_COPY_DEST);
        fill(&upload, len as usize, 7);
        gpu.run(|l| unsafe { l.CopyBufferRegion(&reserved, 0, &upload, 0, len) });
        gpu.run(|l| unsafe { l.CopyBufferRegion(&back, 0, &reserved, 0, len) });
        let want = read(&upload_as_readback(&device, &mut gpu, &upload, len), len as usize);
        let got = read(&back, len as usize);
        let errs = errors(&device);
        eprintln!("{label}: equal {} errors {} {:?}", want == got, errs.len(), errs.first());
        assert_eq!(want, got, "{label}: the bytes came back");
        assert!(errs.is_empty(), "{label}: {errs:?}");
    }
}

/// The upload buffer's bytes as seen by a read-back copy (the reference).
fn upload_as_readback(device: &ID3D12Device, gpu: &mut Gpu, upload: &ID3D12Resource, len: u64) -> ID3D12Resource {
    let back = committed(device, D3D12_HEAP_TYPE_READBACK, len, D3D12_RESOURCE_STATE_COPY_DEST);
    gpu.run(|l| unsafe { l.CopyBufferRegion(&back, 0, upload, 0, len) });
    back
}

/// A BC1 texture with a full chain, copied into a buffer placed in a
/// write-back heap in the PC's memory and from it into another texture,
/// reads back the same.
#[test]
#[ignore = "hardware: the discrete card"]
fn a_texture_parked_in_pc_memory_comes_back_whole() {
    let (device, name) = discrete_device();
    let mut gpu = Gpu::new(device.clone());
    let tex_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 512,
        Height: 512,
        DepthOrArraySize: 6,
        MipLevels: 10,
        Format: DXGI_FORMAT_BC1_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let subs = 60u32;
    let mut fp = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); subs as usize];
    let mut total = 0u64;
    unsafe { device.GetCopyableFootprints(&tex_desc, 0, subs, 0, Some(fp.as_mut_ptr()), None, None, Some(&mut total)) };
    let make_tex = || {
        let mut r: Option<ID3D12Resource> = None;
        unsafe {
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &tex_desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut r,
                )
                .unwrap();
        }
        r.unwrap()
    };
    let (a, b) = (make_tex(), make_tex());
    let upload = committed(&device, D3D12_HEAP_TYPE_UPLOAD, total, D3D12_RESOURCE_STATE_GENERIC_READ);
    fill(&upload, total as usize, 99);
    let shared = heap(&device, total.next_multiple_of(65_536), D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_MEMORY_POOL_L0, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS).unwrap();
    let mut parked: Option<ID3D12Resource> = None;
    unsafe {
        device
            .CreatePlacedResource(&shared, 0, &buffer_desc(total), D3D12_RESOURCE_STATE_COMMON, None, &mut parked)
            .unwrap();
    }
    let parked = parked.unwrap();
    let back_a = committed(&device, D3D12_HEAP_TYPE_READBACK, total, D3D12_RESOURCE_STATE_COPY_DEST);
    let back_b = committed(&device, D3D12_HEAP_TYPE_READBACK, total, D3D12_RESOURCE_STATE_COPY_DEST);
    let copy_all = |l: &ID3D12GraphicsCommandList, buf: &ID3D12Resource, tex: &ID3D12Resource, to_tex: bool| unsafe {
        for (i, f) in fp.iter().enumerate() {
            let t = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(tex),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: i as u32 },
            };
            let p = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(buf),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
            };
            if to_tex {
                l.CopyTextureRegion(&t, 0, 0, 0, &p, None);
            } else {
                l.CopyTextureRegion(&p, 0, 0, 0, &t, None);
            }
        }
    };
    let to_source = |l: &ID3D12GraphicsCommandList, tex: &ID3D12Resource| unsafe {
        let mut b = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, ..Default::default() };
        b.Anonymous.Transition = std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
            pResource: std::mem::transmute_copy(tex),
            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
            StateBefore: D3D12_RESOURCE_STATE_COPY_DEST,
            StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
        });
        l.ResourceBarrier(&[b]);
    };
    gpu.run(|l| {
        copy_all(l, &upload, &a, true);
        to_source(l, &a);
    });
    gpu.run(|l| copy_all(l, &parked, &a, false));
    gpu.run(|l| {
        copy_all(l, &parked, &b, true);
        to_source(l, &b);
    });
    gpu.run(|l| {
        copy_all(l, &back_a, &a, false);
        copy_all(l, &back_b, &b, false);
    });
    let (x, y) = (read(&back_a, total as usize), read(&back_b, total as usize));
    let errs = errors(&device);
    eprintln!("{name}: {} bytes, equal {} errors {} {:?}", total, x == y, errs.len(), errs.first());
    assert_eq!(x, y);
    assert!(errs.is_empty(), "{errs:?}");
}

/// The move of `crate::sparse` `plan_moves`, both ways: a reserved buffer's
/// chunk on the card, copied into a buffer placed over tiles of a heap in
/// the PC's memory and mapped there in the same queue order (the list,
/// then the mapping), reads back its bytes; and back to the card the same.
#[test]
#[ignore = "hardware: the discrete card"]
fn a_chunk_moved_to_pc_memory_and_back_keeps_its_bytes() {
    let (device, name) = discrete_device();
    let mut gpu = Gpu::new(device.clone());
    let chunk = 4 * MB;
    let n = (chunk / 65_536) as u32;
    let card = {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 2 * chunk,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut h: Option<ID3D12Heap> = None;
        unsafe { device.CreateHeap(&desc, &mut h) }.unwrap();
        h.unwrap()
    };
    let pc = heap(&device, 2 * chunk, D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_MEMORY_POOL_L0, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS).unwrap();
    let mut reserved: Option<ID3D12Resource> = None;
    let mut rdesc = buffer_desc(4 * chunk);
    rdesc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    unsafe { device.CreateReservedResource(&rdesc, D3D12_RESOURCE_STATE_COMMON, None, &mut reserved) }.unwrap();
    let reserved = reserved.unwrap();
    let map = |gpu: &Gpu, h: &ID3D12Heap, at_tile: u32| unsafe {
        let start = D3D12_TILED_RESOURCE_COORDINATE { X: n, ..Default::default() };
        let size = D3D12_TILE_REGION_SIZE { NumTiles: n, ..Default::default() };
        let flags = D3D12_TILE_RANGE_FLAG_NONE;
        gpu.queue.UpdateTileMappings(&reserved, 1, Some(&start), Some(&size), h, 1, Some(&flags), Some(&at_tile), Some(&n), D3D12_TILE_MAPPING_FLAG_NONE);
    };
    let placed = |h: &ID3D12Heap, at: u64| {
        let mut r: Option<ID3D12Resource> = None;
        unsafe { device.CreatePlacedResource(h, at, &buffer_desc(chunk), D3D12_RESOURCE_STATE_COMMON, None, &mut r) }.unwrap();
        r.unwrap()
    };
    // Chunk 1 on the card at its second chunk, filled.
    map(&gpu, &card, n);
    let upload = committed(&device, D3D12_HEAP_TYPE_UPLOAD, chunk, D3D12_RESOURCE_STATE_GENERIC_READ);
    fill(&upload, chunk as usize, 3);
    gpu.run(|l| unsafe { l.CopyBufferRegion(&reserved, chunk, &upload, 0, chunk) });
    let want = read(&upload_as_readback(&device, &mut gpu, &upload, chunk), chunk as usize);
    let check = |gpu: &mut Gpu, label: &str| {
        let back = committed(&device, D3D12_HEAP_TYPE_READBACK, chunk, D3D12_RESOURCE_STATE_COPY_DEST);
        gpu.run(|l| unsafe { l.CopyBufferRegion(&back, 0, &reserved, chunk, chunk) });
        let got = read(&back, chunk as usize);
        let errs = errors(&device);
        eprintln!("{name}: {label}: equal {} errors {} {:?}", got == want, errs.len(), errs.first());
        assert_eq!(got, want, "{label}");
        assert!(errs.is_empty(), "{label}: {errs:?}");
    };
    check(&mut gpu, "on the card");
    // To the PC's memory: copy into a buffer over its tiles (PC chunk 1), then map there.
    for (to, at, label) in [(&pc, chunk, "moved to the PC's memory"), (&card, 0, "moved back to the card")] {
        let dest = placed(to, at);
        unsafe {
            gpu.alloc.Reset().unwrap();
            let list: ID3D12GraphicsCommandList =
                gpu.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &gpu.alloc, None).unwrap();
            list.CopyBufferRegion(&dest, 0, &reserved, chunk, chunk);
            list.Close().unwrap();
            gpu.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        }
        map(&gpu, to, (at / 65_536) as u32);
        gpu.wait();
        check(&mut gpu, label);
    }
}
