// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <vector>
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/TriangleMeshSlicer.hpp"

namespace Slic3r { class ModelObject; class PrintObjectRegions; }

// The parts of an object, as the texts named "part" in the job have them, split into regions: their settings, and what
// each has of each layer. Only the parts from one number up to another.
struct SplitObject
{
    Slic3r::PrintObjectRegions                            *regions;
    std::vector<std::vector<Slic3r::ExPolygons>> slices;
    // The parts themselves.
    Slic3r::ModelObject *model;
};

SplitObject split_object(const std::vector<float> &heights, const Slic3r::MeshSlicingParamsEx &params,
                         const Slic3r::PrintConfig &print, const Slic3r::PrintObjectConfig &object,
                         const Slic3r::PrintRegionConfig &region, size_t from = 0, size_t to = size_t(-1));

// Prints the regions of each layer, one after the other.
void print_regions(const std::vector<float> &heights, const Slic3r::MeshSlicingParamsEx &params, const char *heading);
