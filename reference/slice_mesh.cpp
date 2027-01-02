// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own slice_mesh(), slice_mesh_ex(), or that and then detect_surfaces_type(), the wall generator,
// the infill, the areas of supports or the G-code, on a job from the conformance tool, and prints the contours, regions,
// surfaces, walls, infill, areas or G-code. Never shipped.

#include <cstdio>
#include <cstdlib>
#include <vector>
#include <boost/log/core.hpp>
#include <oneapi/tbb/global_control.h>
#include "libslic3r/TriangleMesh.hpp"
#include "libslic3r/TriangleMeshSlicer.hpp"
#include "gcode_text.hpp"
#include "infill.hpp"
#include "job.hpp"
#include "parts.hpp"
#include "support_areas.hpp"
#include "surfaces.hpp"
#include "walls.hpp"

using namespace Slic3r;

template<typename T> static std::vector<T> read(FILE *file, size_t count)
{
    std::vector<T> values(count);

    if (fread(values.data(), sizeof(T), count, file) != count) {
        fprintf(stderr, "the job file is cut short\n");
        exit(2);
    }

    return values;
}

static void print(const char *kind, const Polygon &polygon)
{
    printf("%s", kind);

    for (const Point &point : polygon.points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

JobText job_text;
JobModel job_model;

int main(int argc, char **argv)
{
    FILE *file = argc == 2 ? fopen(argv[1], "rb") : nullptr;

    if (!file)
        return 2;

    // The log would go to standard output, among the contours.
    boost::log::core::get()->set_logging_enabled(false);

    // With several threads the order of a layer's cuts, and so where its contours start, changes from run to run.
    tbb::global_control one_thread(tbb::global_control::max_allowed_parallelism, 1);

    auto header   = read<uint32_t>(file, 5);
    auto lengths  = read<double>(file, 3);
    auto settings = read<double>(file, WALL_NUMBERS + INFILL_NUMBERS + GCODE_NUMBERS);
    auto matrix   = read<double>(file, 12);
    auto vertices = read<float>(file, 3 * header[0]);
    auto indices  = read<int32_t>(file, 3 * header[1]);
    auto heights  = read<float>(file, header[2]);

    // The rest is lines of three parts: "setting", its name and its value, "text", its name and one more text of it, or
    // "own", the number of an object with the name of a setting, and its value there.
    std::string rest;

    for (int letter; (letter = fgetc(file)) != EOF; )
        rest += char(letter);

    std::istringstream lines(rest);

    for (std::string line; std::getline(lines, line); ) {
        size_t      first = line.find('\t'), second = line.find('\t', first + 1);
        std::string kind  = line.substr(0, first), name = line.substr(first + 1, second - first - 1), text;

        if (!unescape_string_cstyle(line.substr(second + 1), text))
            return 2;

        if (kind == "setting")
            job_text.settings.emplace_back(name, text);
        else if (kind == "own")
            job_text.own[std::stoul(name)].emplace_back(name.substr(name.find(' ') + 1), text);
        else
            job_text.texts[name].push_back(text);
    }

    indexed_triangle_set mesh;

    for (size_t i = 0; i < header[0]; ++ i)
        mesh.vertices.emplace_back(vertices[3 * i], vertices[3 * i + 1], vertices[3 * i + 2]);

    for (size_t i = 0; i < header[1]; ++ i)
        mesh.indices.emplace_back(indices[3 * i], indices[3 * i + 1], indices[3 * i + 2]);

    MeshSlicingParamsEx params;
    params.closing_radius = float(lengths[0]);
    params.extra_offset = float(lengths[1]);
    params.resolution = lengths[2];
    params.mode = MeshSlicingParams::SlicingMode(header[3]);

    for (int row = 0; row < 3; ++ row)
        for (int column = 0; column < 4; ++ column)
            params.trafo.matrix()(row, column) = matrix[4 * row + column];

    job_model = { mesh, params.trafo, heights };

    if (header[4] == 0) {
        for (const Polygons &layer : slice_mesh(mesh, heights, params)) {
            printf("layer\n");

            for (const Polygon &polygon : layer)
                print("contour", polygon);
        }

        return 0;
    }

    if (header[4] == 8) {
        params.trafo = Transform3d::Identity();
        print_regions(heights, params, "layer\n");

        return 0;
    }

    if (header[4] == 9) {
        params.trafo = Transform3d::Identity();
        print_filled_regions(heights, params, settings, "layer\n");

        return 0;
    }

    std::vector<ExPolygons> layers;

    // Objects with other layers come one after the other, each from the bottom up.
    for (auto from = heights.begin(); from != heights.end(); ) {
        auto to = std::adjacent_find(from, heights.end(), std::greater_equal<float>());
        to      = to == heights.end() ? to : to + 1;
        append(layers, slice_mesh_ex(mesh, std::vector<float>(from, to), params));
        from = to;
    }

    if (header[4] == 2) {
        print_surfaces(layers, { settings[0], settings[1], int(settings[2]), settings[3] != 0, settings[4] != 0,
                                 int(settings[5]), settings[6], settings[7], int(settings[8]), settings[9] != 0,
                                 settings[10], settings[11] }, "layer\n");

        return 0;
    }

    if (header[4] == 3) {
        print_walls(layers, settings, "layer\n");

        return 0;
    }

    if (header[4] == 4 || header[4] == 5) {
        print_infill(layers, settings, header[4] == 5, "layer\n");

        return 0;
    }

    if (header[4] == 7) {
        print_support_areas(layers, settings, "layer\n");

        return 0;
    }

    if (header[4] == 6) {
        double top = 0.;

        for (size_t i = 2; i < vertices.size(); i += 3)
            top = std::max(top, double(vertices[i]));

        print_gcode(layers, heights, settings, top, params, "=== part ===\n");

        return 0;
    }

    for (const ExPolygons &layer : layers) {
        printf("layer\n");

        for (const ExPolygon &region : layer) {
            print("contour", region.contour);

            for (const Polygon &hole : region.holes)
                print("hole", hole);
        }
    }
}
