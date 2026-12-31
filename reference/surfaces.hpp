// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/ExPolygon.hpp"

struct SurfaceSettings {
    double outer_width, inner_width;
    int    walls;
    bool   is_fully_supported, has_second_bridge_layer;
    // Vase mode, when not negative.
    int    vase_bottom_layers;
};

// Runs PrintObject::detect_surfaces_type() on the layers of an object with one region, and prints each surface as
// "top", "bottom", "bridge" or "internal" with the points of its contour, and then its holes. The heading goes before
// each layer.
void print_surfaces(const std::vector<Slic3r::ExPolygons> &layers, const SurfaceSettings &settings, const char *heading);
