#pragma once
#include <immintrin.h>

// Keep the rest of the DLL at the default x64 instruction set. Only call
// these entry points when Windows reports AVX2 support.
namespace kiyo::simd
{
using V = __m256i;
inline V lanes(int x)
{
    return _mm256_set1_epi16(short(x));
}
inline V load(const BYTE *s)
{
    return _mm256_cvtepu8_epi16(_mm_loadu_si128(reinterpret_cast<const __m128i *>(s)));
}
inline void store(BYTE *dst, V v)
{
    _mm_storeu_si128(reinterpret_cast<__m128i *>(dst),
                     _mm_packus_epi16(_mm256_castsi256_si128(v), _mm256_extracti128_si256(v, 1)));
}
// Multiply by ceil(2^(16+shift)/divisor) and shift. Exact on each bounded
// numerator below. Apply the sign afterwards for C++ truncation toward zero.
template <int divisor, int shift> inline V divide(V magnitude, V sign)
{
    constexpr int multiplier = ((1 << (16 + shift)) + divisor - 1) / divisor;
    auto q = _mm256_srli_epi16(_mm256_mulhi_epu16(magnitude, lanes(multiplier)), shift);
    return _mm256_sign_epi16(q, sign);
}
__declspec(noinline) inline int temporal(BYTE *p, BYTE *prev, int n, int strength)
{
    int i = 0;
    for (; i + 16 <= n; i += 16)
    {
        V a = load(p + i), d = _mm256_sub_epi16(load(prev + i), a), abs = _mm256_abs_epi16(d);
        // Max product: 16 * 16 * 100.
        V factor = _mm256_mullo_epi16(abs, _mm256_subs_epu16(lanes(32), abs));
        V delta = divide<4000, 11>(_mm256_mullo_epi16(factor, lanes(strength)), d);
        V result = _mm256_add_epi16(a, delta);
        store(prev + i, result);
        store(p + i, result);
    }
    return i;
}
inline V average(const BYTE *p, int dx, int dy)
{
    V horizontal = _mm256_add_epi16(load(p - dx), load(p + dx));
    V vertical = _mm256_add_epi16(load(p - dy), load(p + dy));
    return _mm256_srli_epi16(_mm256_add_epi16(_mm256_add_epi16(horizontal, vertical), lanes(2)), 2);
}
template <bool skinMask, bool contrast>
inline int row(BYTE *dst, const BYTE *src, const BYTE *uv, int w, int smooth, int skin, int sharp,
               int local)
{
    int x = 8;
    for (; x + 16 <= w - 8; x += 16)
    {
        V center = load(src + x);
        V edge = _mm256_sub_epi16(center, average(src + x, 1, w));
        V abs = _mm256_abs_epi16(edge);
        V blur = lanes(smooth);
        if constexpr (skinMask)
        {
            // One little-endian UV pair covers two consecutive luma pixels.
            V pairs =
                _mm256_broadcastsi128_si256(_mm_loadu_si128(reinterpret_cast<const __m128i *>(uv + x)));
            V u = _mm256_and_si256(pairs, lanes(255)), v = _mm256_srli_epi16(pairs, 8);
            V mask =
                _mm256_and_si256(_mm256_cmpgt_epi16(lanes(128), u), _mm256_cmpgt_epi16(lanes(180), v));
            mask = _mm256_and_si256(mask, _mm256_and_si256(_mm256_cmpgt_epi16(u, lanes(74)),
                                                           _mm256_cmpgt_epi16(v, lanes(132))));
            V doubled = _mm256_blend_epi32(_mm256_unpacklo_epi16(mask, mask),
                                           _mm256_unpackhi_epi16(mask, mask), 0xf0);
            blur = _mm256_blendv_epi8(blur, lanes(skin), doubled);
        }
        V boost = divide<100, 3>(_mm256_mullo_epi16(abs, lanes(sharp)), edge);
        // Max product: 18 * 18 * 100.
        V weight = _mm256_mullo_epi16(abs, _mm256_subs_epu16(lanes(36), abs));
        V soft = divide<3600, 11>(_mm256_mullo_epi16(weight, blur), edge);
        V result = _mm256_sub_epi16(_mm256_add_epi16(center, boost), soft);
        if constexpr (contrast)
        {
            V delta = _mm256_sub_epi16(center, average(src + x, 8, w * 8));
            V limited = _mm256_min_epi16(_mm256_abs_epi16(delta), lanes(48));
            result = _mm256_add_epi16(result,
                                      divide<200, 4>(_mm256_mullo_epi16(limited, lanes(local)), delta));
        }
        store(dst + x, result);
    }
    return x;
}
__declspec(noinline) inline int detailRow(BYTE *dst, const BYTE *src, const BYTE *uv, int w, int smooth,
                                          int skin, int sharp, int local)
{
    if (skin > smooth)
    {
        if (local)
            return row<true, true>(dst, src, uv, w, smooth, skin, sharp, local);
        return row<true, false>(dst, src, uv, w, smooth, skin, sharp, local);
    }
    if (local)
        return row<false, true>(dst, src, uv, w, smooth, skin, sharp, local);
    return row<false, false>(dst, src, uv, w, smooth, skin, sharp, local);
}
} // namespace kiyo::simd