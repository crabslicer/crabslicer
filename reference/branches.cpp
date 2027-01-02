// SPDX-License-Identifier: AGPL-3.0-only
// Runs the steps of OrcaSlicer's own TreeSupport::generate() for slim, strong and hybrid trees. Never shipped.

#include "open_classes.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "Support/TreeSupport.hpp"
#include "support_areas.hpp"

using namespace Slic3r;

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

static void note(FILE *file, const char *kind, const Polygon &polygon)
{
    fprintf(file, "%s", kind);

    for (const Point &point : polygon.points)
        fprintf(file, " %lld,%lld", (long long) point.x(), (long long) point.y());

    fprintf(file, "\n");
}

static void note(const char *stage, const std::vector<std::vector<SupportNode*>> &layers)
{
    for (size_t i = 0; stages() && i < layers.size(); ++ i)
        for (const SupportNode *node : layers[i]) {
            fprintf(stages(), "%s %zu at=%lld,%lld move=%lld,%lld top=%d/%llx roofs=%d layer=%d z=%llx height=%llx radius=%llx flags=%d%d%d%d parents=%zu\n",
                    stage, i, (long long) node->position.x(), (long long) node->position.y(), (long long) node->movement.x(),
                    (long long) node->movement.y(), node->distance_to_top, bits(node->dist_mm_to_top),
                    node->support_roof_layers_below, node->obj_layer_nr, bits(node->print_z), bits(node->height),
                    bits(node->radius), node->type == ePolygon, node->to_buildplate, node->is_sharp_tail, node->is_processed,
                    node->parents.size());

            if (node->type == ePolygon)
                note(stages(), "  over", node->overhang.contour);
        }
}

static void print_branches(const PrintObject &object, const char *heading)
{
    for (const SupportLayer *layer : object.support_layers()) {
        // Those of a raft have none.
        if (layer->area_groups.empty())
            continue;

        printf("%sbranches/%llx/%llx\n", heading, bits(layer->print_z), bits(layer->height));

        for (const SupportLayer::AreaGroup &group : layer->area_groups) {
            static const char *kinds[] = { "base", "roof", "floor", "first-roof" };
            char name[100];
            snprintf(name, sizeof(name), "%s/%d/%d%d", kinds[group.type], group.interface_id, group.need_infill, group.need_extra_wall);
            note(stdout, name, group.area->contour);

            for (const Polygon &hole : group.area->holes)
                note(stdout, "hole", hole);
        }

        for (const ExPolygon &region : layer->lslices)
            for (const Polygon &polygon : to_polygons(region))
                note(stdout, "outline", polygon);
    }
}

void make_branches(PrintObject &object, const char *heading)
{
    Print &print = *object.print();

    // Without G-code, the object has no copies yet, and the print doesn't know it.
    if (object.m_instances.empty())
        object.m_instances.emplace_back();

    if (print.m_objects.empty())
        print.m_objects.push_back(&object);

    TreeSupport tree(object, object.slicing_parameters());
    tree.throw_on_cancel = []{};

    // As in generate().
    tree.detect_overhangs();
    tree.create_tree_support_layers();
    tree.m_ts_data = object.alloc_tree_support_preview_cache();
    tree.m_ts_data->is_slim = tree.is_slim;

    for (size_t i = 0; stages() && i < object.layer_count(); ++ i)
        for (const ExPolygon &region : object.get_layer(i)->loverhangs) {
            fprintf(stages(), "overhang %zu %d\n", i, int(tree.overhang_types[&region]));
            note(stages(), "  area", region.contour);
        }

    tree.generate_contact_points();
    note("contact", tree.contact_nodes);

    tree.m_ts_data->layer_heights = tree.plan_layer_heights();
    note("planned", tree.contact_nodes);

    tree.drop_nodes();
    note("dropped", tree.contact_nodes);

    tree.smooth_nodes();
    note("smooth", tree.contact_nodes);

    tree.draw_circles();

    if (heading)
        print_branches(object, heading);

    tree.generate_toolpaths();
}
