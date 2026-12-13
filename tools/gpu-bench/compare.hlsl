// Synthetic data only. The input holds exactly 2^22 dwords.
ByteAddressBuffer words : register(t0);
RWStructuredBuffer<uint> result : register(u0);

uint narrow(uint x) {
    uint a = x & 0x7fffffffu;
    uint exp = a >> 23;
    uint bits = (a & 0x7fffffu) | 0x800000u;
    bool small = a < 0x38800000u;
    uint r;
#if FAST && CASE == 8
    uint normal = (a - 0x38000000u + 4095u + ((a >> 13) & 1u)) >> 13;
    precise float tiny = asfloat(a) + 0.5f;
    r = small ? asuint(tiny) - 0x3f000000u : min(normal, 0x7c00u);
#elif FAST || CASE == 8
    uint shift = small ? min(126u - exp, 25u) : 13u;
    bits = small ? bits : a - 0x38000000u;
    uint bias = (1u << (shift - 1)) - 1;
    r = min((bits + bias + ((bits >> shift) & 1)) >> shift, 0x7c00u);
#else
    uint b = a - 0x38000000u;
    uint normal = (b + 4095u + ((b >> 13) & 1)) >> 13;
    uint s = clamp(126u - exp, 1u, 31u);
    bits = exp ? bits : 0u;
    uint q = bits >> s;
    uint low = bits & ((1u << (s - 1)) - 1);
    q += (bits >> (s - 1)) & 1u & ((low != 0 ? 1u : 0u) | q);
    r = small ? q : min(normal, 0x7c00u);
#endif
    if (a > 0x7f800000u) r = 0x7e00u | ((a >> 13) & 1023u);
    return r | ((x >> 16) & 0x8000u);
}

uint slot(uint x, uint k) {
#if FAST
    return ((x >> 3) + (k >> 3)) & 0x1ffffffcu;
#else
    return ((x + k) >> 5) << 2;
#endif
}

[numthreads(64, 1, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    uint x = tid.x * 0x9e3779b9u;
#if CASE == 3 || CASE == 4 || CASE == 7
    // Six static list words. CASE 4 deliberately uses only a few entries
    // to expose the cost of an eager read on a sparse path.
    uint base = ((tid.x >> 6) * 128u) << 2;
#if FAST
    uint t0 = words.Load(base + 68u), t1 = words.Load(base + 92u);
    uint t2 = words.Load(base + 104u), t3 = words.Load(base + 268u);
    uint t4 = words.Load(base + 332u), t5 = words.Load(base + 376u);
#endif
#endif
    [loop] for (uint i = 0; i < 48; ++i) {
        x = x * 1664525u + 1013904223u;
#if CASE == 0 || CASE == 8
        x ^= narrow(x) + (narrow(x ^ 0x5a5a5a5au) << 16);
#elif CASE == 1
        x ^= (slot(x, 544) + slot(x, 736)) ^ (slot(x, 3008) + slot(x, 96));
#elif CASE == 2
        // A bounded table index can never exceed the outer byte cap.
#if FAST
        x ^= min(x, 2097151u) << 2;
#else
        x ^= (min(min(x, 2097151u) << 2, 2147483584u) >> 2) * 4;
#endif
#elif CASE == 3 || CASE == 4 || CASE == 7
#if CASE == 4
        if ((x & 31u) != 0) continue;
#elif CASE == 7
        // Only one in 32 groups needs the table, once.
        if (((tid.x >> 6) & 31u) != 0 || i != 17) continue;
#endif
#if FAST
        x ^= (x & 32u) ? t0 ^ t2 ^ t4 : t1 ^ t3 ^ t5;
#else
        [branch] if (x & 32u)
            x ^= words.Load(base + 68u) ^ words.Load(base + 104u) ^ words.Load(base + 332u);
        else
            x ^= words.Load(base + 92u) ^ words.Load(base + 268u) ^ words.Load(base + 376u);
#endif
#elif CASE == 5 || CASE == 6
    // Aligned particle pairs. Compare contiguous and random patterns.
#if CASE == 5
        uint pos = ((tid.x + i * 128u) & 0x1fffffu) << 3;
#else
        uint pos = (x & 0x1fffffu) << 3;
#endif
#if FAST
        uint2 ab = words.Load2(pos);
#else
        uint2 ab = uint2(words.Load(pos), words.Load(pos + 4));
#endif
        x ^= ab.x + (ab.y << 1);
#else
#error Unknown case
#endif
    }
    result[tid.x] = x;
}
