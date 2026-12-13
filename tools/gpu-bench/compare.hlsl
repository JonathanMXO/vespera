// Synthetic arithmetic only. No game resources or root tables.
RWStructuredBuffer<uint> result : register(u0);

uint narrow(uint x) {
    uint a = x & 0x7fffffffu;
    uint exp = a >> 23;
    uint bits = (a & 0x7fffffu) | 0x800000u;
    bool small = a < 0x38800000u;
    uint r;
#if FAST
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
    [loop] for (uint i = 0; i < 48; ++i) {
        x = x * 1664525u + 1013904223u;
#if CASE == 0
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
#else
#error Unknown case
#endif
    }
    result[tid.x] = x;
}
