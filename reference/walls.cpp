// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own PerimeterGenerator with its own settings. Never shipped.

#include <cstdio>
#include <cstring>
#include <stdexcept>
#include "libslic3r/ExtrusionEntityCollection.hpp"
#include "libslic3r/Feature/FuzzySkin/FuzzySkin.hpp"
#include "libslic3r/Geometry/MedialAxis.hpp"
#include "libslic3r/PerimeterGenerator.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/SurfaceCollection.hpp"
#include "settings.hpp"
#include "walls.hpp"

namespace Slic3r { void reference_gap(const ExPolygon &gap); }

using namespace Slic3r;

// build.sh has the generator hand its gaps over here, in place of filling them with lines.
static ExPolygons gaps;
void Slic3r::reference_gap(const ExPolygon &gap) { gaps.push_back(gap); }

// The port has no fuzzy skin, and here it is off.
namespace Slic3r::Feature::FuzzySkin {
void    group_region_by_fuzzify(PerimeterGenerator &) {}
Polygon apply_fuzzy_skin(const Polygon &polygon, const PerimeterGenerator &, size_t, bool) { return polygon; }
void    apply_fuzzy_skin(Arachne::ExtrusionLine *, const PerimeterGenerator &, bool, bool) {}
}

// Only thin walls and extra walls on overhangs get here, and those are off.
Geometry::MedialAxis::MedialAxis(double, double, const ExPolygon &expolygon) : m_expolygon(expolygon), m_min_width(0), m_max_width(0)
{
    throw std::logic_error("the reference has no medial axis");
}
void Geometry::MedialAxis::build(ThickPolylines *) {}

static void print(const char *kind, const Points &points)
{
    printf("%s", kind);

    for (const Point &point : points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

static void print(const char *kind, const ExPolygon &region)
{
    print(kind, region.contour.points);

    for (const Polygon &hole : region.holes)
        print("hole", hole.points);
}

static unsigned bits(float value)
{
    unsigned result;
    memcpy(&result, &value, sizeof(result));

    return result;
}

static void print(const ExtrusionPaths &paths, const char *kind, int depth, size_t number)
{
    for (const ExtrusionPath &path : paths) {
        const char *role = path.role() == erExternalPerimeter ? "outer" : path.role() == erPerimeter ? "inner" :
                           path.role() == erOverhangPerimeter ? "overhang" : "unexpected";

        Points points;

        for (const auto &point : path.polyline.points)
            points.emplace_back(point.x(), point.y());

        char name[200];

        snprintf(name, sizeof(name), "loop/%zu/%s/%d/%s/%x/%x/%x", number, kind, depth, role,
                 bits(path.width), bits(path.height), bits(float(path.mm3_per_mm)));

        print(name, points);
    }
}

static void print(const ExtrusionEntity &entity, size_t number)
{
    if (auto *line = dynamic_cast<const ExtrusionMultiPath*>(&entity))
        return print(line->paths, "line", line->inset_idx, number);

    // What is left of a wall that was cut.
    if (auto *path = dynamic_cast<const ExtrusionPath*>(&entity))
        return print({ *path }, "line", path->inset_idx, number);

    const auto &loop = dynamic_cast<const ExtrusionLoop&>(entity);
    const char *kind = loop.loop_role() == elrHole ? "hole" : loop.loop_role() == elrInternal ? "innermost" : "outline";
    print(loop.paths, kind, loop.inset_idx, number);
}

WallSettings read_wall_settings(const std::vector<double> &numbers)
{
    size_t next   = 0;
    auto   number = [&] { return numbers.at(next ++); };

    WallSettings settings;
    auto &[flows, nozzle, vase_bottom_layers, region, object, print_config] = settings;

    for (auto &flow : flows)
        for (double &value : flow)
            value = number();

    auto length = [&](auto &option) {
        int  kind  = int(number());
        auto value = number();

        if (kind >= 0)
            option = ConfigOptionFloatOrPercent(value, kind == 1);

        return kind >= 0;
    };

    nozzle = number();
    print_config.nozzle_diameter.values          = { nozzle };
    region.wall_loops.value                      = int(number());
    int sequence                                 = int(number());

    region.wall_sequence.value                   = sequence == 0 ? WallSequence::InnerOuter :
                                                   sequence == 1 ? WallSequence::OuterInner : WallSequence::InnerOuterInner;

    region.wall_direction.value                  = number() != 0 ? WallDirection::Clockwise : WallDirection::CounterClockwise;
    region.precise_outer_wall.value              = number() != 0;
    region.detect_overhang_wall.value            = number() != 0;
    region.overhang_reverse.value                = length(region.overhang_reverse_threshold);
    region.overhang_reverse_internal_only.value  = number() != 0;
    region.alternate_extra_wall.value            = number() != 0;
    region.only_one_wall_first_layer.value       = number() != 0;
    region.only_one_wall_top.value               = length(region.min_width_top_surface);
    set_option(region.gap_infill_speed, number() != 0 ? 30. : 0.);
    region.sparse_infill_line_width              = ConfigOptionFloatOrPercent(number(), false);
    region.sparse_infill_density.value           = number();
    region.infill_wall_overlap.value             = number();
    region.top_bottom_infill_wall_overlap.value  = number();
    print_config.resolution.value                = number();
    print_config.enable_arc_fitting.value        = number() != 0 ? ArcFittingMode::Enabled : ArcFittingMode::Disabled;
    object.brim_type.value                       = btOuterOnly;
    object.brim_width.value                      = number() != 0 ? 5 : 0;
    vase_bottom_layers                           = int(number());
    print_config.spiral_mode.value               = vase_bottom_layers >= 0;

    object.wall_generator.value = number() != 0 ? PerimeterGeneratorType::Arachne : PerimeterGeneratorType::Classic;

    for (auto *percent : { &object.wall_transition_length, &object.wall_transition_filter_deviation, &object.min_bead_width,
                           &object.initial_layer_min_bead_width, &object.min_feature_size })
        percent->value = number();

    for (auto *value : { &object.wall_transition_angle, &object.min_length_factor, &object.wall_maximum_resolution,
                         &object.wall_maximum_deviation })
        value->value = number();

    object.wall_distribution_count.value = int(number());
    region.top_surface_expansion.value           = number();
    region.top_surface_expansion_margin.value    = number();
    region.top_surface_expansion_direction.value = TopSurfaceExpansionDirection(int(number()));

    return settings;
}

void print_walls(const ExtrusionEntityCollection &walls)
{
    for (const ExtrusionEntity *island : walls.entities) {
        printf("island\n");
        size_t count = 0;

        for (const ExtrusionEntity *entity : dynamic_cast<const ExtrusionEntityCollection&>(*island).entities)
            print(*entity, count ++);
    }
}

void print_walls(const std::vector<ExPolygons> &layers, const std::vector<double> &numbers, const char *heading)
{
    WallSettings settings = read_wall_settings(numbers);

    for (size_t i = 0; i < layers.size(); ++ i) {
        const double *values = settings.flows[i == 0 ? 0 : 1];
        auto          line   = [&](int index) { return Flow(float(values[index]), float(values[0]), float(settings.nozzle)); };

        SurfaceCollection slices, infill;

        for (const ExPolygon &region : layers[i])
            slices.surfaces.emplace_back(stInternal, region);

        ExtrusionEntityCollection walls, gap_lines;
        ExPolygons                inner;
        LayerRegionPtrs           no_others;
        gaps.clear();

        PerimeterGenerator generator(&slices, &no_others, values[0], 0., line(2), &settings.region,
                                     &settings.object, &settings.print,
                                     settings.vase_bottom_layers >= 0 && i >= size_t(settings.vase_bottom_layers), 0.,
                                     &walls, &gap_lines, &infill, &inner);

        generator.layer_id           = int(i);
        generator.upper_slices       = i + 1 == layers.size() ? nullptr : &layers[i + 1];
        generator.ext_perimeter_flow = line(1);
        generator.overhang_flow      = values[4] != 0 ? Flow::bridging_flow(float(values[3]), float(settings.nozzle)) : line(3);
        generator.solid_infill_flow  = line(5);
        // As LayerRegion::make_perimeters() has it.
        ExPolygons below;

        if (i > 0) {
            below                  = generator.printable_slices(layers[i - 1]);
            generator.lower_slices = &below;
        }

        bool is_vase = settings.vase_bottom_layers >= 0 && i >= size_t(settings.vase_bottom_layers);

        if (settings.object.wall_generator.value == PerimeterGeneratorType::Arachne && !is_vase)
            generator.process_arachne();
        else
            generator.process_classic();

        printf("%s", heading);

        print_walls(walls);

        for (const Surface &surface : infill.surfaces)
            print("infill", surface.expolygon);

        for (const ExPolygon &region : inner)
            print("inner", region);

        for (const ExPolygon &gap : gaps)
            print("gap", gap);
    }
}
