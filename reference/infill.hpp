// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/ExPolygon.hpp"
#include "libslic3r/TriangleMeshSlicer.hpp"

constexpr size_t INFILL_NUMBERS = 40;

struct WallSettings;

struct SplitObject;

namespace Slic3r { class Print; class PrintObject; }

struct FilledPrint
{
    Slic3r::Print       *print;
    Slic3r::PrintObject *object;
};

// The settings of walls and infill, from the numbers below and those of the job.
WallSettings read_infill_settings(const std::vector<double> &numbers);

// An object with one region whose walls are made and whose areas to fill are known. Only the members that those steps
// use are there. The numbers are as below. The heights are the bottom and the top of each layer, for at least as many
// layers, or nothing when the numbers say it all. An object of several parts has regions of its own in place of the
// layers, and as many of those as they have.
FilledPrint make_filled_print(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &numbers,
                              const std::vector<double> &heights = {}, const SplitObject *parts = nullptr);

// Prints the walls, areas and lines of each region of an object whose parts are in the job, one layer after the other.
// The heights are where it is cut, and the text "height" is how high it is.
void print_filled_regions(const std::vector<float> &heights, const Slic3r::MeshSlicingParamsEx &params,
                          const std::vector<double> &numbers, const char *heading);

// Runs OrcaSlicer's own classes on the layers of an object with one region: the wall generator, then all of
// PrintObject::prepare_infill(), and for fills Layer::make_fills(). Prints for each layer the heading and the areas to
// fill, each named area/kind/angle, and for fills a line for each path: fill/number/kind/width/height/area and its
// points, with the numbers as the bits of floats. The numbers are the walls' and then those that the conformance tool's
// infill_numbers() gives.
void print_infill(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &numbers, bool fills,
                  const char *heading);
