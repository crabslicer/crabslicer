// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own GCode, SeamPlacer and CoolingBuffer classes with its own settings. Never shipped.

#include "open_classes.hpp"
#include "libslic3r/Brim.hpp"
#include "libslic3r/ExclusionVolumeGeometry.hpp"
#include "libslic3r/GCode.hpp"
#include "libslic3r/GCode/CoolingBuffer.hpp"
#include "libslic3r/GCode/ToolOrdering.hpp"
#include "libslic3r/Geometry/ConvexHull.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/MaterialType.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/ShortEdgeCollapse.hpp"
#include "libslic3r/TriangleSetSampling.hpp"
#include "libslic3r/Utils.hpp"
#include "gcode_text.hpp"
#include "infill.hpp"
#include "job.hpp"
#include "parts.hpp"
#include "settings.hpp"
#include "support_areas.hpp"
#include "walls.hpp"

#include <cfloat>

using namespace Slic3r;

// Defined where the reference does not go: painted supports, painted seams, wipe towers, pictures of the print, and
// travels that avoid walls.
namespace Slic3r {
[[noreturn]] static void not_here(int line = __builtin_LINE())
{
    throw std::logic_error("the reference does not have this, line " + std::to_string(line));
}

size_t Print::get_extruder_id(unsigned int) const { return 0; }
bool Print::has_wipe_tower() const { return false; }
Point PrintInstance::shift_without_plate_offset() const { return shift; }
size_t ObjectBase::s_last_id = 0;
unsigned int Print::num_object_instances() const
{
    unsigned int count = 0;

    for (const PrintObject *object : m_objects)
        count += (unsigned int) object->instances().size();

    return count;
}
std::vector<unsigned int> Print::extruders(bool) const { return { 0 }; }
Points Print::first_layer_wipe_tower_corners(bool) const { return {}; }
std::vector<size_t> Print::layers_sorted_for_object(float, float, std::vector<LayerPtrs> &, std::vector<BoundingBox> &,
                                                    VecOfPoints &) { not_here(); }
void AvoidCrossingPerimeters::init_layer(const Layer &) { not_here(); }
Polyline AvoidCrossingPerimeters::travel_to(const GCode &, const Point &, bool *) { not_here(); }
bool RetractWhenCrossingPerimeters::travel_inside_internal_regions(const Layer &, const Polyline &) { not_here(); }
SmallAreaInfillFlowCompensator::~SmallAreaInfillFlowCompensator() {}
double SmallAreaInfillFlowCompensator::modify_flow(double, double, ExtrusionRole) { not_here(); }
Point TimelapsePosPicker::pick_pos(const PosPickCtx &) { not_here(); }
void its_short_edge_collpase(indexed_triangle_set &, size_t) { not_here(); }
TriangleSetSamples sample_its_uniform_parallel(size_t, const indexed_triangle_set &) { not_here(); }
const WipeTowerData &Print::wipe_tower_data(size_t) const { return m_wipe_tower_data; }
bool wipe_tower_layer_is_sparse(const std::vector<WipeTower::ToolChangeResult> &) { not_here(); }
bool wipe_tower_layer_is_combined_away(const std::vector<WipeTower::ToolChangeResult> &) { not_here(); }
bool WipeTower2::use_gap_wall(const PrintConfig &) { not_here(); }
bool WipeTower2::wait_for_temp_enabled(const PrintConfig &) { not_here(); }
const char *flush_planner_queue_command(GCodeFlavor) { not_here(); }
bool TimelapsePosPicker::get_is_clear_to_x0(const PosPickCtx &) { not_here(); }
ExclusionVolumeTravelAvoidance::Result ExclusionVolumeTravelAvoidance::route(const Polyline &, double, double, int) { not_here(); }
bool ExclusionVolumeTravelAvoidance::empty() const { return true; }
#include "utf8_length.inc"

// Parts of the bed that are left out. No printer here has any.
static std::vector<std::vector<BedExcludeRegion>> translated_bed_exclusion_volumes_by_extruder(const Print &) { return {}; }
std::vector<size_t> bed_exclusion_physical_extruders(const Print &, const std::vector<unsigned int> &, size_t, int) { return { 0 }; }
ExPolygons active_bed_exclusion_footprints(const std::vector<std::vector<BedExcludeRegion>> &, const std::vector<size_t> &,
                                           double, double, const Point &, coord_t) { return {}; }
#include "make_skirt.inc"

// A model that is not painted, of one volume, which the first filament is for.
std::map<size_t, ExtruderParams> Model::extruderParamsMap;
GlobalSpeedMap Model::printSpeedMap {};
int ModelVolume::extruder_id() const { return 1; }
#include "model_brim.inc"
}

// The settings of the G-code, over those that the walls and the infill have set.
static Point read_settings(PrintConfig &print, PrintObjectConfig &object, PrintRegionConfig &region,
                           const std::vector<double> &numbers)
{
    size_t next   = WALL_NUMBERS + INFILL_NUMBERS;
    auto   number = [&] { return numbers.at(next ++); };
    auto   one    = [&](auto &option) { set_option(option, number()); };
    auto   whole  = [&](auto &option) { option.value = int(number()); };
    auto   floats = [&](auto &option) { option.values.assign(1, number()); };
    auto   ints   = [&](auto &option) { option.values.assign(1, int(number())); };
    auto   bools  = [&](auto &option) { option.values.assign(1, (unsigned char)(number() != 0)); };
    auto   length = [&](auto &option) { set_option(option, FloatOrPercent(number(), false)); };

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
    ints(print.initial_layer_fan_speed);
    print.high_precision_gcode.value = number() != 0;
    floats(print.retract_after_wipe);
    ints(print.overhang_fan_threshold);

    for (auto *speed : { &region.overhang_1_4_speed, &region.overhang_2_4_speed, &region.overhang_3_4_speed,
                         &region.overhang_4_4_speed }) {
        double value = number();
        set_option(*speed, FloatOrPercent(value, number() != 0));
    }

    print.printable_area.values.clear();

    for (size_t corners = size_t(number()); corners > 0; -- corners) {
        double corner_x = number();
        print.printable_area.values.emplace_back(corner_x, number());
    }

    // The brim. The walls have set its kind by whether they are printed from the outside in beside it.
    object.brim_type.value = BrimType(int(number()));
    one(object.brim_width);
    one(object.brim_object_gap);
    one(object.brim_flow_ratio);
    one(object.brim_ears_max_angle);
    one(object.brim_ears_detection_length);
    object.brim_ears_outer_only.value = number() != 0;
    print.combine_brims.value = number() != 0;
    print.resolution.value = number();
    print.filament_type.values.assign(1, std::array { "PLA", "PETG", "TPU", "PC" }.at(size_t(number())));
    one(object.support_speed);

    print.curr_bed_type.value            = btPEI;
    print.gcode_label_objects.value      = false;
    print.emit_machine_limits_to_gcode.value = false;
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
    set_option(region.enable_overhang_speed, false);
    region.wipe_on_loops.value           = false;
    apply_job_settings(print);
    apply_job_settings(object);
    apply_job_settings(region);

    // As Print::apply() does where it is not set for a kind of lines.
    for (auto *filament : { &region.outer_wall_filament_id, &region.inner_wall_filament_id, &region.sparse_infill_filament_id,
                            &region.internal_solid_filament_id, &region.top_surface_filament_id,
                            &region.bottom_surface_filament_id })
        filament->value = 1;

    print.machine_start_gcode.value = job_text.text("start");
    print.machine_end_gcode.value = job_text.text("end");
    print.time_lapse_gcode.value.clear();
    print.layer_change_gcode.value.clear();
    print.before_layer_change_gcode.value.clear();
    print.filament_start_gcode.values.assign(1, job_text.text("filament_start"));
    print.filament_end_gcode.values.assign(1, job_text.text("filament_end"));

    return Point(x, y);
}

// GCode.cpp keeps custom_gcode_sets_temperature() to itself.
static bool sets_chamber_temperature(const std::string &start)
{
    static const std::regex code("(^|[\r\n])[ \t]*M(141|191)([^0-9]|$)");
    return std::regex_search(start, code);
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
        else if (auto *line = dynamic_cast<ExtrusionMultiPath*>(entity))
            for (ExtrusionPath &path : line->paths)
                path.simplify(resolution);
}

// What the brim wants to know of a model: how high it is, and that it has one volume.
static ModelObject *model_of(PrintObject &object, double height, const BrimPoints &ears)
{
    ModelObject &model  = *static_cast<ModelObject*>(calloc(1, sizeof(ModelObject)));
    ModelVolume &volume = *static_cast<ModelVolume*>(calloc(1, sizeof(ModelVolume)));
    ConfigSubstitutionContext own_settings(ForwardCompatibilitySubstitutionRule::Disable);
    new (&model.config) ModelConfigObject();

    for (const auto &[name, text] : job_text.own[job_text.object])
        model.config.set_deserialize(name, text, own_settings);

    new (&volume.m_transformation) Geometry::Transformation();
    volume.object = &model;
    volume.m_type = ModelVolumeType::MODEL_PART;
    volume.m_id   = object.id();
    volume.m_mesh = std::make_shared<const TriangleMesh>(
        indexed_triangle_set({ { 0, 1, 2 } }, { { 0.f, 0.f, 0.f }, { 1.f, 0.f, 0.f }, { 0.f, 1.f, float(height) } }));
    model.volumes.push_back(&volume);
    model.brim_points = ears;

    groupedVolumeSlices group;
    group.groupId    = 0;
    group.volume_ids = { volume.m_id };
    group.slices     = object.m_layers.front()->lslices;
    object.firstLayerObjSliceByGroups = { group };

    return &model;
}

// What Print::process() does before the skirt.
static void make_brims(Print &print)
{
    DynamicPrintConfig config;
    config.apply(print.m_config, true);
    config.apply(print.m_default_object_config, true);
    config.apply(print.m_default_region_config, true);
    Model::setPrintSpeedTable(config, print.m_config);
    Model::setExtruderParams(config, 1);

    std::vector<std::pair<ObjectID, unsigned int>> filaments;
    std::vector<unsigned int>                      extruders { 0 };

    for (const PrintObject *object : print.m_objects) {
        filaments.emplace_back(object->id(), 1);
        print.m_brimFilamentMap.emplace(object->id(), 0);
    }

    Polygons islands;

    if (print.has_brim())
        make_brim(print, print.make_try_cancel(), islands, print.m_brimMap, print.m_brimMapByInstance, filaments, extruders,
                  &print.m_objectBrimAreasByInstance);
}

// Some of the layers as an object of its own, and where its copies are.
struct Part
{
    size_t                  first;
    std::vector<ExPolygons> layers;
    std::vector<Point>      copies;
    BrimPoints              ears;
};

static std::vector<Part> read_parts(const std::vector<ExPolygons> &layers)
{
    std::vector<Part> parts;

    for (size_t i = 0; i < job_text.texts["object"].size(); ++ i) {
        std::istringstream words(job_text.text("object", i));
        size_t             from, to;
        words >> from >> to;
        parts.push_back({ from, { layers.begin() + from, layers.begin() + to }, {}, {} });

        for (long long x, y; words >> x >> y; )
            parts.back().copies.emplace_back(coord_t(x), coord_t(y));

        std::istringstream ears(job_text.text("ears", i));

        for (float x, y, radius; ears >> x >> y >> radius; )
            parts.back().ears.emplace_back(x, y, 0.f, radius);
    }

    return parts;
}

std::vector<double> layers_of(double model_height)
{
    PrintConfig       print;
    PrintObjectConfig object;
    apply_job_settings(print);
    apply_job_settings(object);
    SlicingParameters slicing = SlicingParameters::create_from_config(print, object, model_height, { 0 }, Vec3d::Ones());

    return generate_object_layers(slicing, layer_height_profile_from_ranges(slicing, {}), object.precise_z_height.value);
}

// As GCode::collect_layers_to_print() does for a print, which also allows an object to start with an empty layer here.
static std::vector<std::vector<GCode::LayerToPrint>> collect_layers(const Print &print, std::vector<LayerTools> &tools)
{
    struct Item { double top; size_t object; GCode::LayerToPrint layer; };
    std::vector<Item> items;

    for (size_t object = 0; object < print.m_objects.size(); ++ object)
        for (const GCode::LayerToPrint &layer : GCode::collect_layers_to_print(*print.m_objects[object], true))
            items.push_back({ layer.print_z(), object, layer });

    std::stable_sort(items.begin(), items.end(), [](const Item &a, const Item &b) { return a.top < b.top; });
    std::vector<std::vector<GCode::LayerToPrint>> layers;

    for (size_t i = 0; i < items.size(); ) {
        size_t end = i + 1;

        while (end < items.size() && items[end].top <= items[i].top + EPSILON)
            ++ end;

        // And as ToolOrdering does, which has no extruder where there is nothing but an empty layer of a support.
        LayerTools own(0.5 * (items[i].top + items[end - 1].top));
        std::vector<GCode::LayerToPrint> layer(print.m_objects.size());

        for (; i < end; ++ i) {
            const GCode::LayerToPrint &one = layer[items[i].object] = items[i].layer;

            if (one.object_layer)
                own.has_object = true;

            if (one.support_layer && !one.support_layer->support_fills.empty())
                own.has_support = true;
        }

        if (own.has_object || own.has_support)
            own.extruders = { 0 };

        tools.push_back(std::move(own));
        layers.push_back(std::move(layer));
    }

    return layers;
}

// As calc_max_layer_height() of ToolOrdering.cpp for one nozzle.
static double most_layer_height(const Print &print)
{
    double most = print.m_config.max_layer_height.get_at(0);

    if (most == 0.)
        most = 0.75 * print.m_config.nozzle_diameter.get_at(0);

    for (const PrintObject *object : print.m_objects)
        most = std::max(most, object->m_config.layer_height.value);

    return most;
}

static void fail(const char *what, size_t layer, double actual, double expected)
{
    fprintf(stderr, "%s %zu is %.17g, not %.17g\n", what, layer, actual, expected);
    exit(3);
}

// A whole print has its heights from a profile. This checks them, with those of the model that an object is made of.
static void check_heights(const std::vector<double> &layers, const float *middles)
{
    for (size_t i = 0; 2 * i < layers.size(); ++ i)
        if (float middle = float(0.5 * (layers[2 * i] + layers[2 * i + 1])); middles[i] != middle)
            fail("the middle of layer", i, middles[i], middle);
}

void print_gcode(const std::vector<ExPolygons> &layers, const std::vector<float> &middles,
                 const std::vector<double> &numbers, double model_height, const MeshSlicingParamsEx &params, const char *heading)
{
    Print *all = nullptr;

    for (const Part &part : read_parts(layers)) {
        job_text.object = all ? all->m_objects.size() : 0;

        if (job_text.texts.count("height") != 0)
            model_height = std::stod(job_text.text("height", job_text.object));

        std::vector<double> own;
        bool                is_whole = false;

        if (size_t count = part.layers.size(); job_text.texts.count("start") != 0) {
            own      = layers_of(model_height);
            is_whole = own.size() == 2 * count;

            if (is_whole)
                check_heights(own, middles.data() + part.first);
            else if (2 * count < own.size())
                // It is as if the model ended on top of its last layer.
                own = layers_of(own[2 * count - 1]);
        }

        if (!own.empty() && own.size() != 2 * part.layers.size())
            fail("the number of layers of object", all ? all->m_objects.size() : 0, double(part.layers.size()), double(own.size() / 2));

        std::optional<SplitObject> split;
        WallSettings               settings = read_infill_settings(numbers);
        read_settings(settings.print, settings.object, settings.region, numbers);

        if (job_text.texts.count("parts") != 0) {
            size_t from, to;
            std::istringstream(job_text.text("parts", job_text.object)) >> from >> to;
            const float *first = middles.data() + part.first;
            split = split_object({ first, first + part.layers.size() }, params, settings.print, settings.object,
                                 settings.region, from, to);
        }

        FilledPrint  filled = make_filled_print(part.layers, numbers, own, split ? &*split : nullptr);
        PrintObject &object = *filled.object;

        if (!all)
            all = filled.print;

        Point shift = read_settings(all->m_config, object.m_config, settings.region, numbers);
        all->m_objects.push_back(&object);

        for (const auto &region : object.m_shared_regions->all_regions) {
            // Parts have theirs already, and some have others than the object.
            if (!split)
                region->m_config = settings.region;

            // Regions with the same settings share them, also those of other objects.
            auto same = std::find_if(all->m_print_regions.begin(), all->m_print_regions.end(),
                                     [&region](const PrintRegion *other) { return other->config() == region->config(); });
            region->m_print_region_id = int(same - all->m_print_regions.begin());

            if (same == all->m_print_regions.end())
                all->m_print_regions.push_back(region.get());
        }

        object.m_print = all;
        static_cast<ObjectBase&>(object).m_id = ObjectID(all->m_objects.size());
        object.m_model_object = model_of(object, is_whole ? model_height : object.m_layers.back()->print_z, part.ears);

        for (const Point &copy : part.copies) {
            PrintInstance instance {};
            instance.print_object   = &object;
            auto         *model    = static_cast<ModelInstance*>(calloc(1, sizeof(ModelInstance)));
            new (&model->m_transformation) Geometry::Transformation();
            model->object          = object.m_model_object;
            object.m_model_object->instances.push_back(model);
            instance.model_instance = model;
            instance.shift          = shift + copy;
            object.m_instances.push_back(instance);
        }
    }

    job_text.object = size_t(-1);
    Print       &print = *all;
    WallSettings usual = read_infill_settings(numbers);
    read_settings(print.m_config, usual.object, usual.region, numbers);
    new (&print.m_default_object_config) PrintObjectConfig(usual.object);
    new (&print.m_default_region_config) PrintRegionConfig(usual.region);
    new (&print.m_brimMap) decltype(print.m_brimMap)();
    new (&print.m_brimFilamentMap) decltype(print.m_brimFilamentMap)();
    new (&print.m_brimMapByInstance) decltype(print.m_brimMapByInstance)();
    new (&print.m_objectBrimAreasByInstance) decltype(print.m_objectBrimAreasByInstance)();
    // With no filament, the bed would be turned off.
    new (&print.m_slice_used_filaments) std::vector<unsigned int>{ 0 };
    new (&print.m_slice_used_filaments_first_layer) std::vector<unsigned int>{ 0 };

    const double resolution = scaled<double>(print.m_config.resolution.value);

    for (size_t i = 0; i < print.m_objects.size(); ++ i) {
        PrintObject *object = print.m_objects[i];

        for (Layer *layer : object->m_layers) {
            layer->make_fills(nullptr);

            for (const ExPolygon &island : layer->lslices)
                layer->lslices_bboxes.emplace_back(get_extents(island));
        }

        if ((object->has_support() && object->m_layers.size() > 1) || object->has_raft())
            make_supports(*object, nullptr, i);

        for (Layer *layer : object->m_layers)
            for (LayerRegion *region : layer->regions()) {
                simplify(region->perimeters, resolution);
                simplify(region->fills, resolution);
            }
    }

    make_brims(print);
    print._make_skirt();

    for (PrintObject *object : print.m_objects)
        for (SupportLayer *layer : object->m_support_layers)
            simplify(layer->support_fills, resolution);

    ToolOrdering ordering;
    std::vector<std::vector<GCode::LayerToPrint>> to_print = collect_layers(print, ordering.m_layer_tools);
    ordering.mark_skirt_layers(print.m_config, most_layer_height(print));

    // From GCode::_do_export().
    // The comments of printers other than Bambu Lab's.
    GCodeProcessor::s_IsBBLPrinter = false;
    GCode &gcode = *new GCode();
    gcode.m_print = &print;
    gcode.m_layer_count = to_print.size();
    gcode.m_curr_print = &print;
    GCodeWriter::full_gcode_comment = false;
    gcode.m_is_role_based_fan_on.fill(false);
    gcode.m_role_based_fan_marker_layer.fill(-1);
    gcode.m_enable_cooling_markers = true;
    gcode.apply_print_config(print.m_config);
    gcode.m_config.apply(print.m_default_object_config);
    gcode.m_config.apply(print.m_default_region_config);
    gcode.set_extruders({ 0 });
    gcode.m_pa_processor = std::make_unique<AdaptivePAProcessor>(gcode);
    gcode.m_cooling_buffer = std::make_unique<CoolingBuffer>(gcode);
    gcode.m_cooling_buffer->set_current_extruder(0, 0);

    for (const Print::SkirtBrimGroup &group : print.skirt_brim_groups())
        for (const Print::SkirtBrimGroup::Brim &brim : group.brims)
            if (!brim.brim.empty())
                gcode.m_objsWithBrim.insert(brim.instances.begin(), brim.instances.end());

    gcode.m_brim_done = gcode.m_objsWithBrim.empty();

    // Printed as it is, with nothing worked out from it.
    fflush(stdout);
    GCode::GCodeOutputStream &file = *new GCode::GCodeOutputStream(stdout, gcode.m_processor);
    const PrintConfig        &config = print.m_config;

    file.write(heading);
    gcode.m_placeholder_parser_integration.init(gcode.m_writer);
    gcode.print_machine_envelope(file, print);

    if (config.auxiliary_fan.value && config.close_fan_the_first_x_layers.get_at(0)) {
        file.write(gcode.m_writer.set_fan(0));
        file.write(gcode.m_writer.set_additional_fan(0));
    }

    const std::string &start = config.machine_start_gcode.value;

    if (config.gcode_flavor != gcfKlipper) {
        gcode._print_first_layer_bed_temperature(file, print, start, 0, true);
        gcode._print_first_layer_extruder_temperatures(file, print, start, 0, false);
    }

    file.write(";TYPE:Custom\n");
    int  chamber       = config.chamber_temperature.get_at(0);
    bool heats_chamber = config.activate_chamber_temp_control.get_at(0) && chamber > 0;

    if (heats_chamber && !sets_chamber_temperature(start))
        file.write(gcode.m_writer.set_chamber_temperature(chamber, true));

    file.writeln(start);
    gcode.m_writer.set_current_position_clear(false);
    bool filters_air = config.support_air_filtration.value && config.activate_air_filtration.get_at(0);

    if (filters_air && config.activate_air_filtration_during_print.get_at(0))
        file.write(gcode.m_writer.set_exhaust_fan(config.during_print_exhaust_fan_speed.get_at(0)));

    file.write(gcode.preamble());

    // What the brim wanted to know of the models is not what the seams want to know.
    if (!job_text.texts["seams"].empty())
        for (PrintObject *object : print.m_objects)
            object->m_model_object = asked_seams();

    gcode.m_seam_placer.init(print, [] {});
    file.write(gcode.set_extruder(0, 0.));

    for (size_t i = 0; i < to_print.size(); ++ i) {
        for (auto *part : { &print.m_config, static_cast<PrintConfig*>(&gcode.m_config) }) {
            part->before_layer_change_gcode.value = job_text.text("before", i);
            part->time_lapse_gcode.value          = job_text.text("timelapse", i);
            part->layer_change_gcode.value        = job_text.text("after", i);
        }

        LayerResult result = gcode.process_layer(print, to_print[i], ordering.m_layer_tools[i], i + 1 == to_print.size(),
                                                 nullptr, size_t(-1));
        file.write(heading);

        file.write(getenv("BEFORE_COOLING") ? result.gcode :
                   gcode.m_cooling_buffer->process_layer(std::move(result.gcode), result.layer_id, result.cooling_buffer_flush));
    }

    file.write(heading);

    if (gcode.m_second_layer_things_done && config.enable_power_loss_recovery.value == PowerLossRecoveryMode::Enable)
        file.write(gcode.m_writer.enable_power_loss_recovery(PowerLossRecoveryMode::Disable));

    file.write(gcode.retract(false, true));
    file.write(gcode.m_writer.set_fan(0));

    if (config.auxiliary_fan.value)
        file.write(gcode.m_writer.set_additional_fan(0));

    file.write(";TYPE:Custom\n");
    DynamicConfig facts;
    facts.set_key_value("layer_num", new ConfigOptionInt(gcode.m_layer_index));
    facts.set_key_value("layer_z", new ConfigOptionFloat(gcode.m_writer.get_position()(2) - config.z_offset.value));
    facts.set_key_value("max_layer_z", new ConfigOptionFloat(gcode.m_max_layer_z));
    facts.set_key_value("filament_extruder_id", new ConfigOptionInt(0));
    file.writeln(gcode.placeholder_parser_process("filament_end_gcode", config.filament_end_gcode.get_at(0), 0, &facts));
    file.writeln(gcode.placeholder_parser_process("machine_end_gcode", config.machine_end_gcode.value, 0, &facts));

    if (heats_chamber)
        file.write(gcode.m_writer.set_chamber_temperature(0, false));

    if (filters_air && config.activate_air_filtration_on_completion.get_at(0))
        file.write(gcode.m_writer.set_exhaust_fan(config.complete_print_exhaust_fan_speed.get_at(0)));

    file.flush();
}
