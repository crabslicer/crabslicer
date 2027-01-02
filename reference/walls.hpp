// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/ExPolygon.hpp"

constexpr size_t WALL_NUMBERS = 51;

namespace Slic3r { class ExtrusionEntityCollection; }

// Runs PerimeterGenerator::process_classic() or process_arachne() on every layer of an object with one region. Prints
// for each layer the heading, "island" before the walls of each, then a line for each path: loop/number/kind/depth/path
// kind/width/height/area and its points, with the last three as the bits of the numbers. Then "infill", "inner" (infill
// without overlap) and "gap" regions. An open wall has the kind "line". The numbers are in the order that the
// conformance tool's wall_numbers() gives them.
void print_walls(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &numbers, const char *heading);

// The same lines for walls that are made.
void print_walls(const Slic3r::ExtrusionEntityCollection &walls);
