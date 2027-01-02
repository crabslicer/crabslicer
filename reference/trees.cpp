// SPDX-License-Identifier: AGPL-3.0-only
// Runs the steps of OrcaSlicer's own generate_support_areas() for organic supports. Never shipped.

#include "open_classes.hpp"

// The steps are static functions, so this takes in the whole file.
#include "Support/TreeSupport3D.cpp"
#include "libslic3r/Model.hpp"
#include "support_areas.hpp"

using namespace Slic3r;
using namespace Slic3r::TreeSupport3D;

// Defined where the reference does not go: in the lines that only other kinds of trees have between their branches.
namespace Slic3r {
namespace FillLightning {
Generator::Generator(PrintObject *, std::vector<Polygons> &, std::vector<Polygons> &, const std::function<void()> &, float)
{
    throw std::logic_error("the reference has no lightning");
}
const Layer &Generator::getTreesForLayer(const size_t &) const { throw std::logic_error("the reference has no lightning"); }
Polylines Layer::convertToLines(const Polygons &, coord_t) const { throw std::logic_error("the reference has no lightning"); }
}
void PrintBase::set_status(int, const std::string &, unsigned int, int) const {}
}

static unsigned long long bits(double value)
{
    unsigned long long result;
    memcpy(&result, &value, sizeof(result));

    return result;
}

// With STAGES=file, each step leaves there what it made, to find the one that differs.
static FILE *stages()
{
    static FILE *file = getenv("STAGES") ? fopen(getenv("STAGES"), "w") : nullptr;

    return file;
}

static void note(const char *kind, const Polygons &polygons)
{
    for (const Polygon &polygon : polygons) {
        fprintf(stages(), "  %s", kind);

        for (const Point &point : polygon.points)
            fprintf(stages(), " %lld,%lld", (long long) point.x(), (long long) point.y());

        fprintf(stages(), "\n");
    }
}

static void note(const char *stage, const std::vector<Polygons> &layers)
{
    for (size_t i = 0; stages() && i < layers.size(); ++ i)
        if (!layers[i].empty()) {
            fprintf(stages(), "%s %zu\n", stage, i);
            note("area", layers[i]);
        }
}

static void note(const char *stage, const SupportGeneratorLayersPtr &layers)
{
    for (size_t i = 0; stages() && i < layers.size(); ++ i)
        if (layers[i]) {
            fprintf(stages(), "%s %zu %llx %llx %llx\n", stage, i, bits(layers[i]->print_z), bits(layers[i]->bottom_z),
                    bits(layers[i]->height));
            note("area", layers[i]->polygons);
        }
}

static void note(const char *stage, const std::vector<SupportElements> &layers)
{
    for (size_t i = 0; stages() && i < layers.size(); ++ i)
        for (const SupportElement &element : layers[i]) {
            const SupportElementState &state = element.state;
            bool is_placed = state.result_on_layer_is_set();

            fprintf(stages(), "%s %zu target=%d:%lld,%lld next=%lld,%lld height=%u top=%u at=%lld,%lld more=%lld foot=%llx still=%u roofs=%u/%u flags=%d%d%d%d%d%d%d above=",
                    stage, i, state.target_height, (long long) state.target_position.x(), (long long) state.target_position.y(),
                    (long long) state.next_position.x(), (long long) state.next_position.y(), state.effective_radius_height,
                    state.distance_to_top, is_placed ? (long long) state.result_on_layer.x() : -1,
                    is_placed ? (long long) state.result_on_layer.y() : -1, (long long) state.increased_to_model_radius,
                    bits(state.elephant_foot_increases), state.dont_move_until, state.missing_roof_layers,
                    state.roof_recovery_dtt, state.to_buildplate, state.to_model_gracious, state.use_min_xy_dist,
                    state.supports_roof, state.can_use_safe_radius, state.skip_ovalisation, state.deleted);

            for (int32_t parent : element.parents)
                fprintf(stages(), "%d,", parent);

            fprintf(stages(), "\n");
            note("influence", element.influence_area);
        }
}

static void remove_missing(SupportGeneratorLayersPtr &layers)
{
    layers.erase(std::remove(layers.begin(), layers.end(), nullptr), layers.end());
}

void make_organic_supports(PrintObject &object, const char *heading)
{
    Print                &print    = *object.print();
    const auto           &slicing  = object.slicing_parameters();
    std::function<void()> go_on    = []{};

    // Without G-code, the object has no copies yet, and the print doesn't know it.
    if (object.m_instances.empty())
        object.m_instances.emplace_back();

    if (print.m_objects.empty())
        print.m_objects.push_back(&object);

    TreeSupport           tree(object, slicing);

    // As in generate_tree_support_3D(), but for what only the window shows of a bed.
    BuildVolume bed;
    bed.m_polygon = tree.m_machine_border.contour;

    // As in generate_support_areas(), for one object without volumes to keep out of or a belt.
    TreeSupportSettings::zero_top_z_gap = object.config().support_top_z_distance < EPSILON;
    const std::vector<size_t> ids{ size_t(std::find(print.m_objects.begin(), print.m_objects.end(), &object) - print.m_objects.begin()) };
    const TreeSupportSettings config{ TreeSupportMeshGroupSettings{ object }, slicing };
    TreeModelVolumes volumes{ object, bed, config.maximum_move_distance, config.maximum_move_distance_slow, ids.front(),
                              std::vector<Polygons>(object.layer_count()) };

    tree.detect_overhangs();
    const size_t raft_count = config.raft_layers.size();
    std::vector<Polygons> overhangs(raft_count + object.layer_count());

    for (size_t i = 0; i < object.layer_count(); ++ i)
        for (ExPolygon &region : object.get_layer(i)->loverhangs) {
            Polygons polygons = to_polygons(region);

            if (tree.overhang_types[&region] == TreeSupport::SharpTail)
                polygons = offset(polygons, scale_(0.2));

            append(overhangs[raft_count + i], polygons);
        }

    // Places on walls.
    std::vector<float> heights = zs_from_layers(object.layers());

    for (const auto &[place, direction] : tree.m_vertical_enforcer_points) {
        size_t layer = std::lower_bound(heights.begin(), heights.end(), place.z()) - heights.begin();

        if (layer > 0 && layer < heights.size()) {
            Polygon circle = make_circle(scale_(0.5), SUPPORT_TREE_CIRCLE_RESOLUTION);
            circle.translate(to_2d(place).cast<coord_t>());
            overhangs[raft_count + layer].emplace_back(std::move(circle));
        }
    }

    note("overhangs", overhangs);
    const size_t highest = precalculate(print, overhangs, config, ids, volumes, go_on);
    const size_t count   = std::max(highest, raft_count);
    const bool   is_raft = raft_count > 0;

    if (count == 0)
        return;

    SupportParameters params(object);
    params.with_sheath = true;

    SupportGeneratorLayerStorage storage;
    SupportGeneratorLayersPtr top, bottom, dense, base_dense, between(count, nullptr);

    if (params.has_top_contacts || is_raft)
        top.assign(count, nullptr);

    if (params.has_bottom_contacts)
        bottom.assign(count, nullptr);

    if (params.has_interfaces() || is_raft)
        dense.assign(count, nullptr);

    if (params.has_base_interfaces() || is_raft)
        base_dense.assign(count, nullptr);

    InterfacePlacer placer{ slicing, params, config, storage, top, dense, base_dense };
    if (highest > 0) {
        std::vector<SupportElements> elements(count);

        generate_initial_areas(object, volumes, config, overhangs, elements, placer, go_on);
        note("tips", elements);
        note("first-top", top);
        note("first-dense", dense);

        create_layer_pathing(volumes, config, elements, go_on);
        note("paths", elements);

        create_nodes_from_area(volumes, config, elements, go_on);
        note("nodes", elements);

        organic_draw_branches(object, volumes, config, elements, bottom, top, placer, between, storage, go_on);
        note("smooth", elements);
        note("last-top", top);
        note("last-bottom", bottom);
        note("last-dense", dense);
        note("last-between", between);
    } else
        generate_raft_contact(object, config, placer);

    for (SupportGeneratorLayersPtr *layers : { &top, &bottom, &dense, &base_dense, &between })
        remove_missing(*layers);

    if (heading) {
        // Those that nothing is left of are not printed later either.
        auto print_filled = [heading](const char *kind, SupportGeneratorLayersPtr layers) {
            layers.erase(std::remove_if(layers.begin(), layers.end(), [](auto *layer) { return layer->polygons.empty(); }), layers.end());
            print_support_layers(kind, layers, heading);
        };

        print_filled("top", top);
        print_filled("bottom", bottom);
        print_filled("dense", dense);
        print_filled("between", between);
    }

    if (highest > 0)
        std::tie(dense, base_dense) =
            generate_interface_layers(object.config(), params, bottom, top, dense, base_dense, between, storage);

    SupportGeneratorLayersPtr raft   = generate_raft_base(object, params, slicing, top, dense, base_dense, between, storage);
    SupportGeneratorLayersPtr layers = generate_support_layers(object, raft, bottom, top, between, dense, base_dense);

    for (SupportGeneratorLayer *layer : layers)
        layer->polygons = intersection(layer->polygons, volumes.m_bed_area);

    generate_support_toolpaths(object.support_layers(), object.config(), params, slicing, raft, bottom, top, between,
                               dense, base_dense);
}
