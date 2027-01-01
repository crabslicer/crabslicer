// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>

#include "libslic3r/ExPolygon.hpp"

// Runs OrcaSlicer's own PrintObjectSupportMaterial on an object as make_filled_print() makes it. Prints the heading
// before each layer of a support, and then a line for the layer itself: kind/top/bottom/height, with the numbers as the
// bits of doubles. After that come its areas and what it holds up. Then the same for each layer that is printed:
// printed/top/height, what it covers, and its lines.
void print_support_areas(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &numbers,
                         const char *heading);
