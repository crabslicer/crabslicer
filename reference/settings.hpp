// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/PrintConfig.hpp"

// The wall settings, read from the numbers that the conformance tool's wall_numbers() gives.
struct WallSettings
{
    // Each: the layer height, the widths of the outer and inner walls and of overhangs, whether those are bridges, and
    // the width of solid infill. First for the first layer.
    double                    flows[2][6];
    double                    nozzle;
    int                       vase_bottom_layers;
    Slic3r::PrintRegionConfig region = Slic3r::PrintRegionConfig::defaults();
    Slic3r::PrintObjectConfig object = Slic3r::PrintObjectConfig::defaults();
    Slic3r::PrintConfig       print  = Slic3r::PrintConfig::defaults();
};

WallSettings read_wall_settings(const std::vector<double> &numbers);
