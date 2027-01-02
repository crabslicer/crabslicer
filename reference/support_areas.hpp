// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>

#include "libslic3r/ExPolygon.hpp"
#include "libslic3r/Support/SupportLayer.hpp"

namespace Slic3r { class ModelObject; class PrintObject; }

// Runs OrcaSlicer's own PrintObjectSupportMaterial on an object as make_filled_print() makes it, once it has its fills.
// Without a heading, it prints nothing. The index is that of the object in the job.
void make_supports(Slic3r::PrintObject &object, const char *heading, size_t index = 0);

// The same, on its own. Prints the heading before each layer of a support, and then a line for the layer itself:
// kind/top/bottom/height, with the numbers as the bits of doubles. After that come its areas and what it holds up. Then
// the same for each layer that is printed: printed/top/height, what it covers, and its lines.
void print_support_areas(const std::vector<Slic3r::ExPolygons> &layers, const std::vector<double> &numbers,
                         const char *heading);

// A model with nothing but what was asked for of its seams.
Slic3r::ModelObject *asked_seams();

// Its own organic supports, for make_supports().
void make_organic_supports(Slic3r::PrintObject &object, const char *heading);

// The other kinds of trees. Before the lines come the layers of their areas: branches/top/height, and each area with its
// kind, number, and whether it is filled or has one more wall.
void make_branches(Slic3r::PrintObject &object, const char *heading);

// Layers of one kind, in the form of print_support_areas().
void print_support_layers(const char *kind, const Slic3r::SupportGeneratorLayersPtr &layers, const char *heading);
