// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own GCode, SeamPlacer and CoolingBuffer classes with its own settings. Never shipped.

#include "open_classes.hpp"
#include "libslic3r/GCode.hpp"
#include "libslic3r/GCode/CoolingBuffer.hpp"
#include "libslic3r/GCode/ToolOrdering.hpp"
#include "libslic3r/Geometry/ConvexHull.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/ShortEdgeCollapse.hpp"
#include "libslic3r/TriangleSetSampling.hpp"
#include "libslic3r/Utils.hpp"
#include "gcode_text.hpp"
#include "infill.hpp"
#include "walls.hpp"

using namespace Slic3r;

// Defined where the reference does not go: brims, supports, painted seams, wipe towers, pictures of the print, and
// travels that avoid walls.
namespace Slic3r {
[[noreturn]] static void not_here() { throw std::logic_error("the reference does not have this"); }

static ExtrusionEntityCollection makeBrimInfillFromPlateCoordinates(const ExPolygons &, const Print &, Polygons &)
{
    not_here();
}

bool Print::has_brim() const { return false; }
size_t Print::get_extruder_id(unsigned int) const { return 0; }
unsigned int Print::num_object_instances() const { return 1; }
std::vector<unsigned int> Print::extruders(bool) const { return { 0 }; }
Points Print::first_layer_wipe_tower_corners(bool) const { return {}; }
std::vector<size_t> Print::layers_sorted_for_object(float, float, std::vector<LayerPtrs> &, std::vector<BoundingBox> &,
                                                    VecOfPoints &) { not_here(); }
indexed_triangle_set FacetsAnnotation::get_facets(const ModelVolume &, EnforcerBlockerType) const { not_here(); }
void AvoidCrossingPerimeters::init_layer(const Layer &) { not_here(); }
Polyline AvoidCrossingPerimeters::travel_to(const GCode &, const Point &, bool *) { not_here(); }
bool RetractWhenCrossingPerimeters::travel_inside_internal_regions(const Layer &, const Polyline &) { not_here(); }
SmallAreaInfillFlowCompensator::~SmallAreaInfillFlowCompensator() {}
double SmallAreaInfillFlowCompensator::modify_flow(double, double, ExtrusionRole) { not_here(); }
Point TimelapsePosPicker::pick_pos(const PosPickCtx &) { not_here(); }
void its_short_edge_collpase(indexed_triangle_set &, size_t) { not_here(); }
TriangleSetSamples sample_its_uniform_parallel(size_t, const indexed_triangle_set &) { not_here(); }
size_t get_utf8_sequence_length(const char *, size_t) { not_here(); }

using namespace ClipperLib;
#include "make_skirt.inc"
}

// The settings of the G-code, over those that the walls and the infill have set.
static Point read_settings(PrintConfig &print, PrintObjectConfig &object, PrintRegionConfig &region,
                           const std::vector<double> &numbers)
{
    size_t next   = WALL_NUMBERS + INFILL_NUMBERS;
    auto   number = [&] { return numbers.at(next ++); };
    auto   one    = [&](auto &option) { option.value = number(); };
    auto   whole  = [&](auto &option) { option.value = int(number()); };
    auto   floats = [&](auto &option) { option.values.assign(1, number()); };
    auto   ints   = [&](auto &option) { option.values.assign(1, int(number())); };
    auto   bools  = [&](auto &option) { option.values.assign(1, (unsigned char)(number() != 0)); };
    auto   length = [&](auto &option) { option = ConfigOptionFloatOrPercent(number(), false); };

    print.gcode_flavor.value = number() != 0 ? gcfMarlinFirmware : gcfMarlinLegacy;

    // Speeds.
    one(region.outer_wall_speed);
    one(region.inner_wall_speed);
    one(region.bridge_speed);
    length(region.internal_bridge_speed);
    one(region.sparse_infill_speed);
    one(region.internal_solid_infill_speed);
    one(region.top_surface_speed);
    one(print.initial_layer_speed);
    one(print.initial_layer_infill_speed);
    one(print.travel_speed);
    length(print.initial_layer_travel_speed);
    one(print.skirt_speed);
    length(region.small_perimeter_speed);
    one(region.small_perimeter_threshold);
    whole(print.slow_down_layers);

    // Accelerations.
    one(object.default_acceleration);
    one(object.outer_wall_acceleration);
    one(object.inner_wall_acceleration);
    one(object.initial_layer_acceleration);
    one(object.travel_acceleration);
    length(print.initial_layer_travel_acceleration);
    length(object.bridge_acceleration);
    length(object.sparse_infill_acceleration);
    length(object.internal_solid_infill_acceleration);
    one(object.top_surface_acceleration);

    // The filament.
    floats(print.filament_diameter);
    floats(print.filament_flow_ratio);
    floats(print.filament_max_volumetric_speed);

    // Retraction.
    floats(print.retraction_length);
    floats(print.retraction_speed);
    floats(print.deretraction_speed);
    floats(print.retraction_minimum_travel);
    bools(print.retract_when_changing_layer);
    floats(print.retract_before_wipe);
    bools(print.wipe);
    floats(print.wipe_distance);
    region.role_based_wipe_speed.value = number() != 0;
    length(region.wipe_speed);
    floats(print.z_hop);
    ints(print.z_hop_types);
    floats(print.travel_slope);

    // Cooling.
    floats(print.fan_min_speed);
    floats(print.fan_max_speed);
    ints(print.close_fan_the_first_x_layers);
    ints(print.full_fan_speed_layer);
    floats(print.fan_cooling_layer_time);
    ints(print.overhang_fan_speed);
    ints(print.internal_bridge_fan_speed);
    bools(print.slow_down_for_layer_cooling);
    floats(print.slow_down_layer_time);
    floats(print.slow_down_min_speed);
    bools(print.dont_slow_down_outer_wall);
    bools(print.reduce_fan_stop_start_freq);

    // The skirt.
    whole(print.skirt_loops);
    one(print.skirt_distance);
    whole(print.skirt_height);
    one(object.skirt_start_angle);
    one(print.min_skirt_length);

    // The rest.
    length(region.seam_gap);
    ints(print.nozzle_temperature_initial_layer);
    ints(print.nozzle_temperature);
    ints(print.hot_plate_temp_initial_layer);
    ints(print.hot_plate_temp);
    one(print.z_offset);
    coord_t x = coord_t(number());
    coord_t y = coord_t(number());

    print.curr_bed_type.value            = btPEI;
    print.gcode_label_objects.value      = false;
    print.exclude_object.value           = false;
    print.use_relative_e_distances.value = true;
    print.gcode_comments.value           = false;
    print.max_volumetric_extrusion_rate_slope.value = 0;
    print.reduce_infill_retraction.value = false;
    print.reduce_crossing_wall.value     = false;
    print.layer_change_gcode.value.clear();
    print.before_layer_change_gcode.value.clear();
    print.filament_start_gcode.values.assign(1, "");
    print.machine_max_acceleration_extruding.values.assign(2, 0.);
    print.machine_max_acceleration_travel.values.assign(2, 0.);
    print.enable_overhang_bridge_fan.values.assign(1, true);
    object.seam_position.value           = spRear;
    region.enable_overhang_speed.value   = false;
    region.wipe_on_loops.value           = false;
    return Point(x, y);
}

static void simplify(ExtrusionEntityCollection &collection, double resolution)
{
    // What PrintObject::simplify_extrusion_path() does without arc fitting.
    for (ExtrusionEntity *entity : collection.entities)
        if (auto *inner = dynamic_cast<ExtrusionEntityCollection*>(entity))
            simplify(*inner, resolution);
        else if (auto *path = dynamic_cast<ExtrusionPath*>(entity))
            path->simplify(resolution);
        else if (auto *loop = dynamic_cast<ExtrusionLoop*>(entity))
            for (ExtrusionPath &path : loop->paths)
                path.simplify(resolution);
}

void print_gcode(const std::vector<ExPolygons> &layers, const std::vector<double> &numbers, const char *heading)
{
    FilledPrint  filled = make_filled_print(layers, numbers);
    Print       &print  = *filled.print;
    PrintObject &object = *filled.object;
    PrintRegion &region = *object.m_shared_regions->all_regions.front();
    Point        shift  = read_settings(print.m_config, object.m_config, region.m_config, numbers);

    new (&print.m_default_object_config) PrintObjectConfig(object.m_config);
    new (&print.m_default_region_config) PrintRegionConfig(region.m_config);
    new (&print.m_brimMap) decltype(print.m_brimMap)();
    new (&print.m_supportBrimMap) decltype(print.m_supportBrimMap)();
    new (&print.m_objectBrimAreas) decltype(print.m_objectBrimAreas)();
    new (&print.m_supportBrimAreas) decltype(print.m_supportBrimAreas)();
    print.m_objects.push_back(&object);
    print.m_print_regions.push_back(&region);
    region.m_print_region_id = 0;
    // With no filament, the bed would be turned off.
    new (&print.m_slice_used_filaments) std::vector<unsigned int>{ 0 };
    new (&print.m_slice_used_filaments_first_layer) std::vector<unsigned int>{ 0 };
    object.m_print = &print;
    object.m_model_object = static_cast<ModelObject*>(calloc(1, sizeof(ModelObject)));
    PrintInstance instance {};
    instance.print_object   = &object;
    instance.model_instance = static_cast<ModelInstance*>(calloc(1, sizeof(ModelInstance)));
    instance.shift          = shift;
    object.m_instances.push_back(instance);

    for (Layer *layer : object.m_layers) {
        LayerRegion &only = *layer->get_region(0);
        layer->make_fills(nullptr, nullptr, nullptr);
        simplify(only.perimeters, scaled<double>(print.m_config.resolution.value));
        simplify(only.fills, scaled<double>(print.m_config.resolution.value));
        for (const ExPolygon &island : layer->lslices)
            layer->lslices_bboxes.emplace_back(get_extents(island));
    }

    print._make_skirt();

    // From GCode::_do_export().
    // The comments of printers other than Bambu Lab's.
    GCodeProcessor::s_IsBBLPrinter = false;
    GCode &gcode = *new GCode();
    gcode.m_print = &print;
    gcode.m_layer_count = object.m_layers.size();
    gcode.m_curr_print = &print;
    GCodeWriter::full_gcode_comment = false;
    gcode.m_is_role_based_fan_on.fill(false);
    gcode.m_role_based_fan_marker_layer.fill(-1);
    gcode.m_enable_cooling_markers = true;
    gcode.apply_print_config(print.m_config);
    gcode.m_config.apply(print.m_default_object_config);
    gcode.m_config.apply(print.m_default_region_config);
    gcode.set_extruders({ 0 });
    gcode.m_cooling_buffer = std::make_unique<CoolingBuffer>(gcode);
    gcode.m_cooling_buffer->set_current_extruder(0);

    printf("%s", heading);
    printf("%s", gcode.m_writer.set_bed_temperature(print.m_config.hot_plate_temp_initial_layer.get_at(0), true).c_str());
    int nozzle = print.m_config.nozzle_temperature_initial_layer.get_at(0);
    if (nozzle > 0) {
        printf("%s", gcode.m_writer.set_temperature(nozzle, false, 0).c_str());
        printf("%s", gcode.m_writer.set_temperature(nozzle, true, 0).c_str());
    }
    gcode.m_writer.set_current_position_clear(false);
    gcode.m_writer.init_extruder(0);
    printf("%s", gcode.preamble().c_str());
    gcode.m_seam_placer.init(print, [] {});
    printf("%s", gcode.set_extruder(0, 0.).c_str());

    for (Layer *layer : object.m_layers) {
        LayerTools tools(layer->print_z);
        tools.extruders  = { 0 };
        tools.has_object = true;
        tools.has_skirt  = true;
        GCode::LayerToPrint to_print;
        to_print.object_layer    = layer;
        to_print.original_object = &object;
        LayerResult result = gcode.process_layer(print, { to_print }, tools, layer == object.m_layers.back(), nullptr, 0);
        printf("%s", heading);
        if (getenv("BEFORE_COOLING"))
            printf("%s", result.gcode.c_str());
        else
            printf("%s", gcode.m_cooling_buffer->process_layer(std::move(result.gcode), result.layer_id, true).c_str());
    }

    printf("%s", heading);
    printf("%s", gcode.retract(false, true).c_str());
    printf("%s", gcode.m_writer.set_fan(0).c_str());
}
