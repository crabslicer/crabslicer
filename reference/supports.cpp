// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own SupportGridPattern, which SupportMaterial.cpp keeps to itself. Never shipped.

#include "supports.hpp"

#include <algorithm>
#include <cassert>
#include <set>

#include <agg/agg_path_storage.h>
#include <agg/agg_pixfmt_gray.h>
#include <agg/agg_rasterizer_scanline_aa.h>
#include <agg/agg_renderer_base.h>
#include <agg/agg_renderer_scanline.h>
#include <agg/agg_rendering_buffer.h>
#include <agg/agg_scanline_p.h>

#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/Flow.hpp"
#include "libslic3r/Geometry.hpp"
#include "libslic3r/MutablePolygon.hpp"
#include "libslic3r/PrintConfig.hpp"

#define SUPPORT_USE_AGG_RASTERIZER
#define SUPPORT_SURFACES_OFFSET_PARAMETERS jtSquare, 0.

namespace Slic3r {

// On its own, so that the linker doesn't take it for the one in SupportMaterial.cpp.
namespace {
#include "support_grid.inc"
}

Polygons support_shapes(const Polygons &support, const Polygons &left_out, const SupportShape &shape)
{
    SupportGridParams params(PrintObjectConfig::defaults(), Flow(0.4f, 0.2f, 0.4f));
    params.style           = shape.is_snug ? smsSnug : smsGrid;
    params.grid_resolution = shape.spacing;
    params.support_angle   = shape.angle;
    params.extrusion_width = shape.line_width;

    SupportGridPattern pattern(&support, &left_out, params);

    return pattern.extract_support(shape.growth, shape.fills_holes);
}

} // namespace Slic3r
