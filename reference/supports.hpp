// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include "libslic3r/Polygon.hpp"

namespace Slic3r {

struct SupportShape {
    bool    is_snug;
    double  spacing;
    double  angle;
    double  line_width;
    coord_t growth;
    bool    fills_holes;
};

Polygons support_shapes(const Polygons &support, const Polygons &left_out, const SupportShape &shape);

} // namespace Slic3r
