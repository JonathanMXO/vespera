// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released; LICENSE.txt, NOTICES.txt), as C functions for `larp_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of three pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// and the textures placed on 4 KiB apart from the others (below).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last. It is held there by a `Holder` of ours, which also keeps the count
// of the bytes taken in each heap ("unit", below): a heap a pool cut the piece from, or the heap of
// a texture's own. `larp_gpu::mips` asks for it to find the heaps that only textures it may drop still
// hold, and drops those to give the heap back (`larp_d3d12ma_piece`, `larp_d3d12ma_live`).
//
// Past the card's target (`mode` below) a texture is placed best fit (`PACK`: the allocator's
// STRATEGY_MIN_MEMORY, the smallest free range that holds it) in the heaps there are, looked at
// fullest first (`larp_d3d12ma_sort`), so the free space of nearly empty heaps is the last taken
// and those heaps can empty. A texture moved out of a nearly empty heap (`EVACUATE`,
// `larp_gpu::mips`: a shown texture made again and copied on the card) is placed only in a heap
// there is with more bytes taken than the heap it leaves: never that heap, never an empty one,
// never a heap made for it; with no such room it is not placed at all.
#include "D3D12MemAlloc.h"

#include <atomic>
#include <new>
#include <mutex>
#include <unordered_map>

// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

struct Heaps {
    D3D12MA::Allocator* allocator;
    // [0] textures that are no targets, [1] targets, [2] textures placed on 4 KiB (no targets).
    D3D12MA::Pool* pools[3];
    UINT64 block;
};

// The bytes taken in each unit, by the unit's address (its heap's, or the piece's where the allocator
// names no heap). A unit's entry goes when its last piece does: a heap made later at the same address
// starts a new one.
static std::mutex g_units_lock;
static std::unordered_map<UINT64, UINT64> g_units;

// The private data that holds a texture's piece: gives the piece back, and takes its bytes off its
// unit, when the host destroys the texture.
class Holder final : public IUnknown {
public:
    Holder(D3D12MA::Allocation* piece, UINT64 unit, UINT64 bytes, UINT64 size)
        : m_refs(1), m_piece(piece), m_unit(unit), m_bytes(bytes), m_size(size) {
        m_piece->AddRef();
        std::lock_guard<std::mutex> lock(g_units_lock);
        g_units[m_unit] += m_bytes;
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** out) override {
        if (!out) return E_POINTER;
        if (riid == __uuidof(IUnknown)) {
            *out = static_cast<IUnknown*>(this);
            AddRef();
            return S_OK;
        }
        *out = nullptr;
        return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++m_refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG left = --m_refs;
        if (left == 0) delete this;
        return left;
    }
    UINT64 unit() const { return m_unit; }
    UINT64 bytes() const { return m_bytes; }
    UINT64 size() const { return m_size; }

private:
    ~Holder() {
        {
            std::lock_guard<std::mutex> lock(g_units_lock);
            auto at = g_units.find(m_unit);
            if (at != g_units.end()) {
                at->second = at->second > m_bytes ? at->second - m_bytes : 0;
                if (at->second == 0) g_units.erase(at);
            }
        }
        // After the count: the allocator may release the heap with it.
        m_piece->Release();
    }
    std::atomic<ULONG> m_refs;
    D3D12MA::Allocation* m_piece;
    UINT64 m_unit, m_bytes, m_size;
};

// `larp_d3d12ma_texture`'s `mode`: best fit in the heaps looked at fullest first; and a texture moved
// out of a nearly empty heap (module comment).
static const UINT32 PACK = 1;
static const UINT32 EVACUATE = 2;

// Whether `piece`, placed for a texture that leaves the unit `avoid` with `floor` bytes taken there,
// lies uphill: in another unit with more than `floor` bytes taken (the piece's own not counted yet:
// its holder counts it). Moving only uphill empties the heap left and fills one fuller than it.
static bool uphill(D3D12MA::Allocation* piece, UINT64 avoid, UINT64 floor) {
    ID3D12Heap* heap = piece->GetHeap();
    const UINT64 unit = heap ? reinterpret_cast<UINT64>(heap) : 0;
    if (unit == 0 || unit == avoid) return false;
    std::lock_guard<std::mutex> lock(g_units_lock);
    auto at = g_units.find(unit);
    return at != g_units.end() && at->second > floor;
}

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

// The allocator and its pools of heaps of `block` bytes.
extern "C" HRESULT larp_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block, Heaps** heaps) {
    *heaps = nullptr;
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    Heaps made = {};
    made.block = block;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made.allocator);
    for (int i = 0; SUCCEEDED(hr) && i < 3; ++i) {
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = block;
        hr = made.allocator->CreatePool(&pool, &made.pools[i]);
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made.pools)
            if (pool) pool->Release();
        if (made.allocator) made.allocator->Release();
        return hr;
    }
    *heaps = new Heaps(made);
    return S_OK;
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// DirectX-Headers exposes the COM return buffer explicitly on Windows GNU.
static D3D12_RESOURCE_ALLOCATION_INFO allocation_info(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
#if defined(_MSC_VER) || !defined(_WIN32)
    return device->GetResourceAllocationInfo(0, 1, desc);
#else
    D3D12_RESOURCE_ALLOCATION_INFO info;
    return *device->GetResourceAllocationInfo(&info, 0, 1, desc);
#endif
}

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = allocation_info(device, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small`; `how` as
// `larp_d3d12ma_texture`'s, without the 4; `mode`, `avoid` and `floor` as its own.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, D3D12_RESOURCE_STATES state, BOOL grow,
                     UINT32 mode, UINT64 avoid, UINT64 floor, ID3D12Resource** texture, UINT32* how) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    D3D12MA::Allocation* piece = nullptr;
    HRESULT hr;
    if (info->SizeInBytes > heaps->block) {
        // A texture moved is never given a heap of its own: that would take more than it frees.
        if (mode & EVACUATE) return E_OUTOFMEMORY;
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &piece);
        *how = 2;
    } else {
        D3D12MA::ALLOCATION_DESC in = {};
        in.CustomPool = heaps->pools[on_small ? 2 : target];
        const D3D12MA::ALLOCATION_FLAGS fit =
            (mode & (PACK | EVACUATE)) ? D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY : D3D12MA::ALLOCATION_FLAG_NONE;
        const bool never = !grow || (mode & EVACUATE);
        in.Flags = fit | (never ? D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE : D3D12MA::ALLOCATION_FLAG_NONE);
        hr = heaps->allocator->AllocateMemory(&in, info, &piece);
        if (FAILED(hr) && !grow && !(mode & EVACUATE)) {
            in.Flags = fit;
            hr = heaps->allocator->AllocateMemory(&in, info, &piece);
            *how = 1;
        }
        if (SUCCEEDED(hr) && (mode & EVACUATE) && !uphill(piece, avoid, floor)) {
            piece->Release();
            return E_OUTOFMEMORY;
        }
    }
    if (FAILED(hr)) return hr;
    hr = device->CreatePlacedResource(piece->GetHeap(), piece->GetOffset(), desc, state, nullptr, IID_PPV_ARGS(texture));
    if (SUCCEEDED(hr)) {
        // The unit the piece lies in: a pool's heap (all of its `block` bytes go back with its last
        // piece), or a heap of the texture's own (its bytes).
        ID3D12Heap* heap = piece->GetHeap();
        const bool own = *how == 2;
        const UINT64 unit = heap ? reinterpret_cast<UINT64>(heap) : reinterpret_cast<UINT64>(piece);
        Holder* holder = new (std::nothrow) Holder(piece, unit, piece->GetSize(), own ? piece->GetSize() : heaps->block);
        if (!holder) {
            hr = E_OUTOFMEMORY;
        } else {
            hr = (*texture)->SetPrivateDataInterface(PIECE, holder);
            holder->Release();
        }
    }
    // The texture holds the piece now (through its holder); where it does not, this gives the piece back.
    piece->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment.
// `mode`: `PACK`, best fit; `EVACUATE`, a texture moved out of the unit `avoid`, where `floor` bytes
// are taken: placed uphill only (`uphill`), never in a heap made for it, else E_OUTOFMEMORY.
extern "C" HRESULT larp_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, UINT32 mode, UINT64 avoid,
                                           UINT64 floor, ID3D12Resource** texture, UINT64* bytes, UINT32* how,
                                           UINT64* saved) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    if (on_4k(device, &desc, &info)) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, state, grow, mode, avoid, floor, texture, how))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, state, grow, mode, avoid, floor, texture, how);
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void larp_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

// The pools' heaps: their count and bytes (a pass over them, for a line said now and then), and how
// many of them are empty and kept. What `larp_d3d12ma_bytes` counts beyond these bytes is in heaps
// of one texture.
extern "C" void larp_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes, UINT64* spare) {
    *count = 0;
    *bytes = 0;
    *spare = 0;
    for (D3D12MA::Pool* pool : heaps->pools) {
        D3D12MA::Statistics s = {};
        pool->GetStatistics(&s);
        *count += s.BlockCount;
        *bytes += s.BlockBytes;
        *spare += pool->GetEmptyBlockCount();
    }
}

// How many empty heaps each pool keeps instead of giving them back to the driver (the number is
// `crate::cardmem`'s word); the empty heaps of a pool past `count` go back now. A heap given back
// the moment it empties had a late read of the title's land in its range.
extern "C" void larp_d3d12ma_spares(Heaps* heaps, UINT64 count) {
    for (D3D12MA::Pool* pool : heaps->pools) pool->SetSpareBlocks(static_cast<size_t>(count));
}

// The pools' heaps are looked at fullest first from now on (`D3D12MA::Pool::SortBlocksByFreeSize`):
// asked now and then while the card's use is past its target, as heaps fill and empty out of order.
extern "C" void larp_d3d12ma_sort(Heaps* heaps) {
    for (D3D12MA::Pool* pool : heaps->pools) pool->SortBlocksByFreeSize();
}

// The unit `texture`'s piece lies in, the piece's bytes and the unit's size (what goes back to the
// system with its last piece); false for a texture these heaps did not place.
extern "C" int larp_d3d12ma_piece(ID3D12Resource* texture, UINT64* unit, UINT64* bytes, UINT64* size) {
    *unit = 0;
    *bytes = 0;
    *size = 0;
    IUnknown* held = nullptr;
    UINT length = sizeof(held);
    if (!texture || FAILED(texture->GetPrivateData(PIECE, &length, &held)) || length != sizeof(held) || !held)
        return 0;
    // Only a `Holder` is set under `PIECE`; the host gave a reference with it.
    const Holder* holder = static_cast<Holder*>(held);
    *unit = holder->unit();
    *bytes = holder->bytes();
    *size = holder->size();
    held->Release();
    return 1;
}

// The bytes taken now in each of `count` units (0 for a unit with no piece left).
extern "C" void larp_d3d12ma_live(const UINT64* units, UINT64* live, size_t count) {
    std::lock_guard<std::mutex> lock(g_units_lock);
    for (size_t i = 0; i < count; ++i) {
        auto at = g_units.find(units[i]);
        live[i] = at == g_units.end() ? 0 : at->second;
    }
}
