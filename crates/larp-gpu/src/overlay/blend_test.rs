//! The glass drawn by a real device over a picture in memory.

use super::*;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::core::Interface;

/// The device of the adapter `LARP_TEST_ADAPTER` names a part of, else the default one.
fn device() -> ID3D12Device {
    let mut device = None;
    // SAFETY: plain object creation.
    unsafe {
        let wanted = std::env::var("LARP_TEST_ADAPTER").ok();
        let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
        let named = |a: &IDXGIAdapter1| {
            let desc = a.GetDesc1().unwrap();
            let name = String::from_utf16_lossy(&desc.Description);
            wanted.as_ref().is_some_and(|w| name.contains(w.as_str()))
        };
        let adapter = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(named);
        assert!(wanted.is_none() || adapter.is_some(), "no such adapter");
        match &adapter {
            Some(a) => D3D12CreateDevice(a, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap(),
            None => D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap(),
        }
    }
    device.unwrap()
}

fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, size: u64, flags: D3D12_RESOURCE_FLAGS) -> ID3D12Resource {
    let state = match kind {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain object creation.
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap();
    }
    made.unwrap()
}

/// `picture` as [`record`] lays it over `frame` (both rows of RGBA), and the microseconds the
/// card took for one of `times` drawings.
fn compose(
    device: &ID3D12Device,
    (frame, w, h): (&[[u8; 4]], u32, u32),
    (picture, pw, ph): (&[[u8; 4]], u32, u32),
    at: (u32, u32),
    ground: u8,
    times: u32,
) -> (Vec<[u8; 4]>, f64) {
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    let pitch = (w * 4).next_multiple_of(256);
    // SAFETY: a device, queue and list of the test's own, waited for before anything is read.
    unsafe {
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
            .unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        let mut back = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .unwrap();
        let back: ID3D12Resource = back.unwrap();
        let rtvs: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .unwrap();
        let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&back, None, rtv);

        let up = buffer(device, D3D12_HEAP_TYPE_UPLOAD, u64::from(pitch * h), D3D12_RESOURCE_FLAG_NONE);
        let mut data = std::ptr::null_mut();
        up.Map(0, None, Some(&mut data)).unwrap();
        for y in 0..h as usize {
            let row = &frame[y * w as usize..(y + 1) * w as usize];
            std::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), data.cast::<u8>().add(y * pitch as usize), row.len() * 4);
        }
        let shown = buffer(device, D3D12_HEAP_TYPE_UPLOAD, u64::from(pw * ph * 4), D3D12_RESOURCE_FLAG_NONE);
        shown.Map(0, None, Some(&mut data)).unwrap();
        std::ptr::copy_nonoverlapping(picture.as_ptr().cast::<u8>(), data.cast::<u8>(), picture.len() * 4);

        let rows = |b: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(b),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: pitch },
                },
            },
        };
        let texture = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let mut queries: Option<ID3D12QueryHeap> = None;
        device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut queries)
            .unwrap();
        let queries = queries.unwrap();
        let pass = Pass::new(device).unwrap();
        let mut behind = Behind::default();
        let s = Shown { format, output: (w, h), picture: &shown, pitch: pw * 4, at, size: (pw, ph), ground };
        // Drawn `times` times, each over the frame anew; the copies of the frame are timed alone
        // first and taken off.
        let mut spent = [0f64; 2];
        let read = buffer(device, D3D12_HEAP_TYPE_READBACK, u64::from(pitch * h) + 256, D3D12_RESOURCE_FLAG_NONE);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        for (n, draws) in [false, true].into_iter().enumerate() {
            list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            for i in 0..times {
                list.CopyTextureRegion(&texture, 0, 0, 0, &rows(&up), None);
                if draws {
                    record(&pass, device, &list, &back, rtv, (false, 200.0), s, &mut behind, |bytes| {
                        Some(buffer(device, D3D12_HEAP_TYPE_DEFAULT, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS))
                    })
                    .expect("drawn");
                    if i + 1 < times && let Some((own, _)) = &behind.buffers {
                        // One list draws again here: the buffers as a new list finds them.
                        let from = [D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE];
                        let to = [D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS];
                        for j in 0..3 {
                            list.ResourceBarrier(&[transition(&own[j], from[j], to[j])]);
                        }
                    }
                }
            }
            list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &read, u64::from(pitch * h));
            if draws {
                list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyTextureRegion(&rows(&read), 0, 0, 0, &texture, None);
            }
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, n as u64 + 1).unwrap();
            fence.SetEventOnCompletion(n as u64 + 1, Default::default()).unwrap();
            device.GetDeviceRemovedReason().unwrap();
            read.Map(0, None, Some(&mut data)).unwrap();
            let ticks = data.cast::<u8>().add((pitch * h) as usize).cast::<[u64; 2]>().read_unaligned();
            spent[n] = (ticks[1] - ticks[0]) as f64 * 1e6 / queue.GetTimestampFrequency().unwrap() as f64;
            if !draws {
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
            }
        }
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h as usize {
            let row = data.cast::<u8>().add(y * pitch as usize).cast::<[u8; 4]>();
            out.extend((0..w as usize).map(|x| row.add(x).read_unaligned()));
        }
        (out, (spent[1] - spent[0]) / f64::from(times))
    }
}

/// Stripes of black and white under the glass come out even and no brighter than their mean; the
/// letters stay; where the picture has nothing, and outside it, the frame is as it was.
#[test]
fn glass_softens_only_what_is_under_it() {
    let (w, h) = (640u32, 360u32);
    let frame: Vec<[u8; 4]> = (0..w * h).map(|i| if (i % w) / 2 % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
    let (pw, ph, ground) = (200u32, 100u32, 64u8);
    let mut picture = vec![[20u8, 20, 30, ground]; (pw * ph) as usize];
    picture[(50 * pw + 100) as usize] = [255, 248, 241, 255];
    picture[0] = [0; 4];
    let (out, _) = compose(&device(), (&frame, w, h), (&picture, pw, ph), (40, 30), ground, 1);
    let at = |x: u32, y: u32| out[(y * w + x) as usize];
    let inside: Vec<i32> = (60..220).map(|x| i32::from(at(x, 60)[1])).collect();
    let (low, high) = (*inside.iter().min().unwrap(), *inside.iter().max().unwrap());
    assert!(high - low <= 12, "stripes through the glass: {low}..{high}");
    assert!((40..128).contains(&high), "the glass's brightness: {high}");
    assert_eq!(at(140, 80)[..3], [255, 248, 241]);
    assert_eq!(at(40, 30), frame[(30 * w + 40) as usize]);
    for (x, y) in [(39, 60), (240, 60), (100, 29), (100, 130), (0, 0), (639, 359)] {
        assert_eq!(at(x, y), frame[(y * w + x) as usize], "outside at {x},{y}");
    }
    // Without a ground the picture is laid over the frame as it is.
    let (out, _) = compose(&device(), (&frame, w, h), (&picture, pw, ph), (40, 30), 0, 1);
    assert!(out[(60 * w + 100) as usize][1].abs_diff(out[(60 * w + 102) as usize][1]) > 150);
}

#[test]
fn what_is_read_stays_inside_the_output() {
    for (at, size) in [((0, 0), (300, 40)), ((1172, 28), (720, 1024)), ((1700, 1000), (400, 300))] {
        let u = Under::of(at, size, (1920, 1080));
        assert!(u.from.0 + u.size.0 <= 1920 && u.from.1 + u.size.1 <= 1080, "{u:?}");
        assert!(u.grid.0 * u.cell >= u.size.0 && u.grid.1 * u.cell >= u.size.1, "{u:?}");
        assert!(u.from.0 <= at.0 && u.from.1 <= at.1);
    }
}

/// The panels over real pictures: `LARP_PANEL_PICTURES` is a folder of frames (`*.frame`: width,
/// height, RGBA) and of other crates' panels (`*.panel`: width, height, x, y, ground, RGBA);
/// each pair is written as a `.ppm`, and what the card took is printed.
#[test]
#[ignore = "writes pictures; run with LARP_PANEL_PICTURES"]
fn panels_over_frames() {
    let Some(dir) = std::env::var_os("LARP_PANEL_PICTURES") else { return };
    let read = |kind: &str, words: usize| -> Vec<(String, Vec<u32>, Vec<[u8; 4]>)> {
        let mut found: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| Some(e.ok()?.path())).collect();
        found.sort();
        found
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == kind))
            .map(|p| {
                let all: Vec<[u8; 4]> = std::fs::read(&p).unwrap().chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
                let head = all[..words].iter().map(|&c| u32::from_le_bytes(c)).collect();
                (p.file_stem().unwrap().to_string_lossy().into_owned(), head, all[words..].to_vec())
            })
            .collect()
    };
    let device = device();
    let mut panels = read("panel", 5);
    for (name, w, h, px, ground) in super::super::painted::samples(1080) {
        panels.push((name.to_owned(), vec![w, h, 21, 21, u32::from(ground)], px));
    }
    for (frame, size, under) in read("frame", 2) {
        for (panel, p, px) in &panels {
            let ground = p[4] as u8;
            let (out, us) = compose(&device, (&under, size[0], size[1]), (px, p[0], p[1]), (p[2], p[3]), ground, 200);
            println!("{frame} {panel} {}x{}: {us:.1} us", p[0], p[1]);
            let mut ppm = format!("P6 {} {} 255\n", size[0], size[1]).into_bytes();
            ppm.extend(out.iter().flat_map(|c| [c[0], c[1], c[2]]));
            std::fs::write(std::path::Path::new(&dir).join(format!("{frame}-{panel}.ppm")), ppm).unwrap();
        }
    }
}
