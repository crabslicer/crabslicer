// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/ExPolygon.hpp"

// Round beds have hundreds of corners.
constexpr size_t GCODE_NUMBERS = 1100;

// The bottom and the top of each layer that OrcaSlicer makes of a model this high with the settings of the job, or
// nothing when it has none. Ends the program if the layers were cut elsewhere than in their middles.
std::vector<double> layers_of_model(const std::vector<float> &middles, double model_height);

// Runs OrcaSlicer's own exporter on the layers of an object with one region, and prints for each layer the heading and
// its G-code. What comes before the first layer and after the last one is printed with those. The numbers are those of
// the infill, and then those that the conformance tool's gcode_numbers() gives. The heights are as for make_filled_print(), and
// the model may end a little above or below the last of them.
void print_gcode(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &heights,
                 const std::vector<double> &numbers, double model_height, const char *heading);
