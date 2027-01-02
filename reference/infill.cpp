// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own PrintObject, Layer and Fill classes with its own settings. Never shipped.

#include "open_classes.hpp"
#include "libslic3r/ExtrusionEntityCollection.hpp"
#include "libslic3r/Fill/FillAdaptive.hpp"
#include "libslic3r/Fill/FillLightning.hpp"
#include "libslic3r/I18N.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/Print.hpp"
#include "infill.hpp"
#include "job.hpp"
#include "settings.hpp"
#include "walls.hpp"

using namespace Slic3r;

// Defined where the reference does not go: in the drawing of the window, and in patterns that the port does not have.
namespace Slic3r {
[[noreturn]] static void not_here(int line = __builtin_LINE())
{
    throw std::logic_error("the reference does not have this, line " + std::to_string(line));
}

bool PrintObject::infill_only_where_needed = false;
I18N::translate_fn_type I18N::translate_fn = nullptr;
std::string log_memory_info(bool) { return {}; }
bool check_layer_id_pattern(const std::string &, int) { return false; }
std::vector<Vec3d> triangulate_expolygon_3d(const ExPolygon &, coordf_t, bool) { not_here(); }
// The rest of it is for printers with a belt.
Transform3d PrintObject::trafo_sliced() const { return this->trafo_centered(); }
indexed_triangle_set ModelObject::raw_indexed_triangle_set() const { not_here(); }

namespace FillAdaptive {
std::vector<double> adaptive_fill_line_spacing(const PrintObject &) { return {}; }
Eigen::Quaterniond transform_to_octree() { not_here(); }
Eigen::Quaterniond transform_to_world() { not_here(); }
OctreePtr build_octree(const indexed_triangle_set &, const std::vector<Vec3d> &, coordf_t, bool) { not_here(); }
void OctreeDeleter::operator()(Octree *) {}
}
namespace FillLightning {
GeneratorPtr build_generator(const PrintObject &, const std::function<void()> &) { not_here(); }
void GeneratorDeleter::operator()(Generator *) {}
}
}

static unsigned bits(float value)
{
    unsigned result;
    memcpy(&result, &value, sizeof(result));

    return result;
}

static void print(const char *kind, const Points &points)
{
    printf("%s", kind);

    for (const Point &point : points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

static const char *name_of(SurfaceType type)
{
    switch (type) {
    case stTop:            return "top";
    case stBottom:         return "bottom";
    case stBottomBridge:   return "bridge";
    case stInternal:       return "sparse";
    case stInternalSolid:  return "solid";
    case stInternalBridge: return "internal-bridge";
    default:               return "unexpected";
    }
}

static const char *name_of(ExtrusionRole role)
{
    switch (role) {
    case erTopSolidInfill:       return "top";
    case erBottomSurface:        return "bottom";
    case erBridgeInfill:         return "bridge";
    case erInternalInfill:       return "sparse";
    case erSolidInfill:          return "solid";
    case erInternalBridgeInfill: return "internal-bridge";
    default:                     return "unexpected";
    }
}

static InfillPattern pattern(double number)
{
    static const InfillPattern patterns[] = { ipRectilinear, ipAlignedRectilinear, ipMonotonic, ipMonotonicLine, ipGrid,
                                              ipTriangles, ipStars, ipCubic, ipCrossHatch };

    return patterns[int(number)];
}

WallSettings read_infill_settings(const std::vector<double> &numbers)
{
    WallSettings       settings = read_wall_settings(numbers);
    PrintRegionConfig &region   = settings.region;
    PrintObjectConfig &object   = settings.object;

    size_t next   = WALL_NUMBERS;
    auto   number = [&] { return numbers.at(next ++); };
    auto   width  = [&](auto &option) { option = ConfigOptionFloatOrPercent(number(), false); };

    auto   length = [&](auto &option) {
        bool is_percent = number() != 0;
        option = ConfigOptionFloatOrPercent(number(), is_percent);
    };

    double first_layer_height = number();
    settings.print.initial_layer_print_height.value = first_layer_height;
    object.layer_height.value = number();
    width(settings.print.initial_layer_line_width);
    width(region.outer_wall_line_width);
    width(region.inner_wall_line_width);
    width(region.internal_solid_infill_line_width);
    width(region.top_surface_line_width);
    width(region.sparse_infill_line_width);
    region.top_shell_layers.value               = int(number());
    region.bottom_shell_layers.value            = int(number());
    region.top_shell_thickness.value            = number();
    region.bottom_shell_thickness.value         = number();
    region.sparse_infill_pattern.value          = pattern(number());
    region.top_surface_pattern.value            = pattern(number());
    region.bottom_surface_pattern.value         = pattern(number());
    region.internal_solid_infill_pattern.value  = pattern(number());
    region.top_surface_density.value            = number();
    region.bottom_surface_density.value         = number();
    region.infill_direction.value               = number();
    region.solid_infill_direction.value         = number();
    length(region.infill_anchor);
    length(region.infill_anchor_max);
    object.thick_bridges.value                  = number() != 0;
    object.thick_internal_bridges.value         = number() != 0;
    region.minimum_sparse_infill_area.value     = number();
    region.bridge_density.value                 = number();
    object.internal_bridge_density.value        = number();

    if (settings.vase_bottom_layers >= 0)
        settings.print.spiral_mode.value = true;

    // The port fills narrow solid areas as it does the others.
    object.detect_narrow_internal_solid_infill.value = false;

    apply_job_settings(settings.print);
    apply_job_settings(object);
    apply_job_settings(region);

    return settings;
}

FilledPrint make_filled_print(const std::vector<ExPolygons> &layers, const std::vector<double> &numbers,
                              const std::vector<double> &heights)
{
    WallSettings       settings           = read_infill_settings(numbers);
    PrintRegionConfig &region             = settings.region;
    PrintObjectConfig &object             = settings.object;
    double             first_layer_height = settings.print.initial_layer_print_height.value;

    // Print and PrintObject can only be made from a whole Model, and need all of OrcaSlicer to be destroyed. The steps
    // below use nothing but these members of theirs; the rest is empty, which is all zeros.
    Print       &print_job    = *static_cast<Print*>(calloc(1, sizeof(Print)));
    PrintObject &print_object = *static_cast<PrintObject*>(calloc(1, sizeof(PrintObject)));
    new (&print_job.m_config) PrintConfig(settings.print);
    new (&print_object.m_config) PrintObjectConfig(object);
    new (&print_object.m_trafo) Transform3d(Transform3d::Identity());
    print_object.m_print          = &print_job;
    print_object.m_size           = Vec3crd(scale_(200), scale_(200), scale_(200));
    print_object.m_shared_regions = new PrintObjectRegions();
    print_object.m_shared_regions->all_regions.emplace_back(new PrintRegion(region, 0, 0));
    const PrintRegion &print_region = *print_object.m_shared_regions->all_regions.front();

    // How high the model is makes no difference to what is below it.
    SlicingParameters slicing = SlicingParameters::create_from_config(settings.print, object, 1., { 0 }, Vec3d::Ones());
    print_object.m_slicing_params = slicing;
    double top = 0.;

    for (size_t i = 0; i < layers.size(); ++ i) {
        double bottom = top;

        top = !heights.empty() ? heights.at(2 * i + 1) :
              bottom + (i == 0 && !slicing.has_raft() ? first_layer_height : object.layer_height.value);

        // As new_layers() does.
        Layer *layer  = new Layer(slicing.raft_layers() + i, &print_object, top - bottom,
                                  top + slicing.object_print_z_min, 0.5 * (bottom + top));
        Layer *below  = i == 0 ? nullptr : print_object.m_layers.back();
        layer->lslices     = layers[i];
        layer->lower_layer = below;

        if (below)
            below->upper_layer = layer;

        layer->add_region(&print_region)->slices.set(layers[i], stInternal);
        print_object.m_layers.push_back(layer);
    }

    for (Layer *layer : print_object.m_layers) {
        LayerRegion &only = *layer->get_region(0);
        only.make_perimeters(only.slices, {}, &only.fill_surfaces, &only.fill_no_overlap_expolygons);
        only.fill_expolygons = to_expolygons(only.fill_surfaces.surfaces);
    }

    // What prepare_infill() does. STEPS=n does only the first n, to find the step that differs.
    int steps = getenv("STEPS") ? atoi(getenv("STEPS")) : 100;
    print_object.detect_surfaces_type();

    for (Layer *layer : print_object.m_layers)
        layer->get_region(0)->prepare_fill_surfaces();

    if (steps > 1)
        print_object.discover_vertical_shells();

    if (steps > 2)
        print_object.discover_horizontal_shells();

    if (steps > 3)
        print_object.process_external_surfaces();

    if (steps > 4)
        print_object.clip_fill_surfaces();

    if (steps > 5)
        print_object.bridge_over_infill();

    if (steps > 6)
        print_object.combine_infill();

    return { &print_job, &print_object };
}

void print_infill(const std::vector<ExPolygons> &layers, const std::vector<double> &numbers, bool fills,
                  const char *heading)
{
    for (Layer *layer : make_filled_print(layers, numbers).object->m_layers) {
        LayerRegion &only = *layer->get_region(0);
        printf("%s", heading);

        for (const Surface &surface : only.fill_surfaces.surfaces) {
            char name[100];
            snprintf(name, sizeof(name), "area/%s/%x", name_of(surface.surface_type), bits(float(surface.bridge_angle)));
            print(name, surface.expolygon.contour.points);

            for (const Polygon &hole : surface.expolygon.holes)
                print("hole", hole.points);
        }

        if (!fills)
            continue;

        layer->make_fills(nullptr);
        size_t count = 0;

        for (const ExtrusionEntity *fill : only.fills.entities) {
            const auto &collection = static_cast<const ExtrusionEntityCollection&>(*fill);

            for (const ExtrusionEntity *entity : collection.entities) {
                const auto &path = static_cast<const ExtrusionPath&>(*entity);
                Points      points;

                for (const auto &point : path.polyline.points)
                    points.emplace_back(point.x(), point.y());

                char name[100];

                snprintf(name, sizeof(name), "fill/%zu/%s/%x/%x/%x", count, name_of(path.role()), bits(path.width),
                         bits(path.height), bits(float(path.mm3_per_mm)));

                print(name, points);
            }

            ++ count;
        }
    }
}
