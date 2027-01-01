// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

// On ARM, Eigen works out a*b+c in one step, which rounds once instead of twice. x86 builds of OrcaSlicer take two
// steps. Loading ARM's own functions first and then hiding the feature from Eigen makes it take two here as well.
#if defined(__ARM_NEON)
#include <arm_neon.h>
#undef __ARM_FEATURE_FMA
#define vfmaq_n_f32(sum, a, b) vaddq_f32(sum, vmulq_n_f32(a, b))
#endif
