// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/ExPolygon.hpp"

// Round beds have hundreds of corners.
constexpr size_t GCODE_NUMBERS = 1100;

// Runs OrcaSlicer's own exporter on the layers of an object with one region, and prints for each layer the heading and
// its G-code. What comes before the first layer and after the last one is printed with those. The numbers are those of
// the infill, and then those that the conformance tool's gcode_numbers() gives. The middles are where the layers were cut.
// With the settings of a whole print, this ends the program if OrcaSlicer would have cut them elsewhere.
void print_gcode(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<float> &middles,
                 const std::vector<double> &numbers, double model_height, const char *heading);
