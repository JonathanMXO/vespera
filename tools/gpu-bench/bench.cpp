// Independent D3D12 A/B runner for the synthetic kernels in compare.hlsl.
// Each dispatch overwrites every output. Copy both results outside the timed regions.
#define NOMINMAX
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <algorithm>
#include <array>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <stdexcept>
#include <vector>

using Microsoft::WRL::ComPtr;
using Bytes = std::vector<unsigned char>;

static void check(HRESULT result) {
    if (FAILED(result)) {
        std::fprintf(stderr, "HRESULT %08lx\n", result);
        throw std::runtime_error("D3D12 failure");
    }
}

static Bytes read_shader(const wchar_t* file) {
    std::ifstream in(file, std::ios::binary | std::ios::ate);
    if (!in || in.tellg() <= 0) throw std::runtime_error("Empty shader");
    Bytes code(static_cast<size_t>(in.tellg()));
    in.seekg(0);
    if (!in.read(reinterpret_cast<char*>(code.data()), code.size()))
        throw std::runtime_error("Short read");
    return code;
}

int wmain(int argc, wchar_t** argv) try {
    if (argc != 3) throw std::runtime_error("Expected two compute shader paths");
    constexpr UINT groups = 4096, samples = 41, warmup = 8;
    constexpr UINT bytes = groups * 64 * sizeof(UINT);
    constexpr UINT timeBytes = samples * 4 * sizeof(UINT64);
    ComPtr<IDXGIFactory6> factory;
    check(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> adapter;
    check(factory->EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                              IID_PPV_ARGS(&adapter)));
    DXGI_ADAPTER_DESC1 desc{};
    check(adapter->GetDesc1(&desc));
    if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) throw std::runtime_error("Software adapter");
    std::printf("Adapter: %ls\n", desc.Description);
    ComPtr<ID3D12Device> device;
    check(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&device)));
    D3D12_COMMAND_QUEUE_DESC q{};
    q.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    ComPtr<ID3D12CommandQueue> queue;
    check(device->CreateCommandQueue(&q, IID_PPV_ARGS(&queue)));
    UINT64 hz = 0;
    check(queue->GetTimestampFrequency(&hz));
    if (!hz) throw std::runtime_error("No timestamp frequency");
    D3D12_ROOT_PARAMETER params[2]{};
    params[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    params[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
    D3D12_ROOT_SIGNATURE_DESC sig{};
    sig.NumParameters = 2;
    sig.pParameters = params;
    ComPtr<ID3DBlob> blob;
    check(D3D12SerializeRootSignature(&sig, D3D_ROOT_SIGNATURE_VERSION_1, &blob, nullptr));
    ComPtr<ID3D12RootSignature> root;
    check(device->CreateRootSignature(0, blob->GetBufferPointer(), blob->GetBufferSize(),
                                      IID_PPV_ARGS(&root)));
    auto buffer = [&](UINT size, bool gpu, bool upload = false) {
        D3D12_HEAP_PROPERTIES heap{};
        heap.Type = upload ? D3D12_HEAP_TYPE_UPLOAD :
            (gpu ? D3D12_HEAP_TYPE_DEFAULT : D3D12_HEAP_TYPE_READBACK);
        heap.CreationNodeMask = heap.VisibleNodeMask = 1;
        D3D12_RESOURCE_DESC r{};
        r.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        r.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        r.Width = size;
        r.Height = r.DepthOrArraySize = r.MipLevels = r.SampleDesc.Count = 1;
        r.Flags = gpu ? D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS : D3D12_RESOURCE_FLAG_NONE;
        ComPtr<ID3D12Resource> result;
        check(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &r,
            upload ? D3D12_RESOURCE_STATE_GENERIC_READ :
                (gpu ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS : D3D12_RESOURCE_STATE_COPY_DEST),
            nullptr, IID_PPV_ARGS(&result)));
        return result;
    };
    ComPtr<ID3D12PipelineState> pso[2];
    ComPtr<ID3D12Resource> outputs[2];
    for (int i = 0; i != 2; ++i) {
        const auto code = read_shader(argv[i + 1]);
        D3D12_COMPUTE_PIPELINE_STATE_DESC p{};
        p.pRootSignature = root.Get();
        p.CS = {code.data(), code.size()};
        check(device->CreateComputePipelineState(&p, IID_PPV_ARGS(&pso[i])));
        outputs[i] = buffer(bytes, true);
    }
    auto back = buffer(timeBytes + 2 * bytes, false);
    D3D12_QUERY_HEAP_DESC hd{};
    hd.Type = D3D12_QUERY_HEAP_TYPE_TIMESTAMP;
    hd.Count = samples * 4;
    ComPtr<ID3D12QueryHeap> stamps;
    check(device->CreateQueryHeap(&hd, IID_PPV_ARGS(&stamps)));
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> list;
    check(device->CreateCommandAllocator(q.Type, IID_PPV_ARGS(&allocator)));
    check(device->CreateCommandList(0, q.Type, allocator.Get(), nullptr, IID_PPV_ARGS(&list)));
    // A fixed 16 MiB input in local memory. Neither setup nor readback
    // is timed. All root SRV indices in compare.hlsl must be in bounds.
    constexpr UINT inputBytes = 16u << 20;
    auto upload = buffer(inputBytes, false, true);
    auto input = buffer(inputBytes, true);
    void* ptr = nullptr;
    D3D12_RANGE noRead{};
    check(upload->Map(0, &noRead, &ptr));
    for (UINT n = 0; n < inputBytes / sizeof(UINT); ++n)
        static_cast<UINT*>(ptr)[n] = (n * 0x9e3779b9u) ^ (n >> 3);
    upload->Unmap(0, nullptr);
    D3D12_RESOURCE_BARRIER trInput{};
    trInput.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    trInput.Transition = {input.Get(), 0, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                          D3D12_RESOURCE_STATE_COPY_DEST};
    list->ResourceBarrier(1, &trInput);
    list->CopyBufferRegion(input.Get(), 0, upload.Get(), 0, inputBytes);
    trInput.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_DEST;
    trInput.Transition.StateAfter = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    list->ResourceBarrier(1, &trInput);
    list->SetComputeRootSignature(root.Get());
    list->SetComputeRootShaderResourceView(1, input->GetGPUVirtualAddress());
    for (UINT n = 0; n < samples + warmup; ++n) {
        for (UINT k = 0; k < 2; ++k) {
            const UINT i = (n + k) & 1;
            const UINT at = n < warmup ? 0 : (n - warmup) * 4 + i * 2;
            list->SetPipelineState(pso[i].Get());
            list->SetComputeRootUnorderedAccessView(0, outputs[i]->GetGPUVirtualAddress());
            if (n >= warmup) list->EndQuery(stamps.Get(), D3D12_QUERY_TYPE_TIMESTAMP, at);
            list->Dispatch(groups, 1, 1);
            D3D12_RESOURCE_BARRIER order{};
            order.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
            order.UAV.pResource = outputs[i].Get();
            list->ResourceBarrier(1, &order);
            if (n >= warmup) list->EndQuery(stamps.Get(), D3D12_QUERY_TYPE_TIMESTAMP, at + 1);
        }
    }
    list->ResolveQueryData(stamps.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0, hd.Count, back.Get(), 0);
    for (UINT i = 0; i < 2; ++i) {
        D3D12_RESOURCE_BARRIER tr{};
        tr.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
        tr.Transition = {outputs[i].Get(), 0, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                         D3D12_RESOURCE_STATE_COPY_SOURCE};
        list->ResourceBarrier(1, &tr);
        list->CopyBufferRegion(back.Get(), timeBytes + i * bytes, outputs[i].Get(), 0, bytes);
    }
    check(list->Close());
    ComPtr<ID3D12Fence> fence;
    check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    ID3D12CommandList* lists[] = {list.Get()};
    queue->ExecuteCommandLists(1, lists);
    check(queue->Signal(fence.Get(), 1));
    check(fence->SetEventOnCompletion(1, nullptr));
    check(device->GetDeviceRemovedReason());
    void* mapped = nullptr;
    check(back->Map(0, nullptr, &mapped));
    const auto* ticks = static_cast<const UINT64*>(mapped);
    const auto* data = static_cast<const unsigned char*>(mapped) + timeBytes;
    const bool equal = std::memcmp(data, data + bytes, bytes) == 0;
    std::array<double, samples> us[2];
    for (UINT n = 0; n != samples; ++n) {
        for (UINT i = 0; i < 2; ++i) {
            const UINT at = n * 4 + i * 2;
            if (ticks[at + 1] <= ticks[at]) throw std::runtime_error("Invalid timestamp");
            us[i][n] = (ticks[at + 1] - ticks[at]) * 1e6 / hz;
        }
    }
    D3D12_RANGE empty{};
    back->Unmap(0, &empty);
    if (!equal) throw std::runtime_error("Output mismatch");
    for (auto& series : us) std::sort(series.begin(), series.end());
    std::printf("equal_words=%u pairs=%u median_us=%.3f,%.3f p95_us=%.3f,%.3f\n",
        static_cast<UINT>(bytes / 4), samples, us[0][20], us[1][20], us[0][38], us[1][38]);
    return 0;
} catch (const std::exception& e) {
    std::fprintf(stderr, "%s\n", e.what());
    return 1;
}
