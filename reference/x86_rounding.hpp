// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

// On ARM, Eigen works out a*b+c in one step, which rounds once instead of twice. x86 builds of OrcaSlicer take two
// steps. Loading ARM's own functions first and then hiding the feature from Eigen makes it take two here as well.
#if defined(__ARM_NEON)
#include <arm_neon.h>
#undef __ARM_FEATURE_FMA
#define vfmaq_n_f32(sum, a, b) vaddq_f32(sum, vmulq_n_f32(a, b))
#endif

// A number that fits no integer becomes the smallest one on x86 and the nearest one on ARM. C++ allows either.
inline long long x86_to_integer(double value)
{
    return value >= -9223372036854775808.0 && value < 9223372036854775808.0 ? (long long) value : -9223372036854775807LL - 1;
}
