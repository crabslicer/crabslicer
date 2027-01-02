// SPDX-License-Identifier: AGPL-3.0-only
// Runs the steps of OrcaSlicer's own PrintObjectSupportMaterial::generate(). Never shipped.

#include "open_classes.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/Support/SupportCommon.hpp"
#include "libslic3r/Support/SupportMaterial.hpp"
#include "infill.hpp"
#include "job.hpp"
#include "support_areas.hpp"

using namespace Slic3r;

// Defined where the reference does not go: a model without parts that say where supports go, painted or not.
std::vector<Polygons> PrintObject::slice_support_volumes(const ModelVolumeType) const { return {}; }
indexed_triangle_set FacetsAnnotation::get_facets_strict(const ModelVolume &, EnforcerBlockerType) const
{
    throw std::logic_error("the reference has no painted supports");
}
std::vector<int> ModelVolume::get_extruders() const { return { 1 }; }

static unsigned long long bits(double value)
{
    unsigned long long result;
    memcpy(&result, &value, sizeof(result));

    return result;
}

static void print(const char *kind, const Polygons &polygons)
{
    for (const Polygon &polygon : polygons) {
        printf("%s", kind);

        for (const Point &point : polygon.points)
            printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

        printf("\n");
    }
}

void print_support_layers(const char *kind, const SupportGeneratorLayersPtr &layers, const char *heading)
{
    for (const SupportGeneratorLayer *layer : layers) {
        printf("%s%s/%llx/%llx/%llx%s\n", heading, kind, bits(layer->print_z), bits(layer->bottom_z), bits(layer->height),
               layer->bridging ? "/bridge" : "");
        print("area", layer->polygons);

        if (layer->overhang_polygons)
            print("overhang", *layer->overhang_polygons);
    }
}

static unsigned bits(float value)
{
    unsigned result;
    memcpy(&result, &value, sizeof(result));

    return result;
}

static void print(const ExtrusionPath &path, size_t index, size_t count, const char *kind = "")
{
    printf("%s%s/%zu/%zu/%x/%x/%x", kind, path.role() == erSupportMaterialInterface ? "dense" : "base", index + 1, count,
           bits(path.width), bits(path.height), bits(float(path.mm3_per_mm)));

    for (const Point3 &point : path.polyline.points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

// What is in order inside of something in order is one with it.
static void print(const ExtrusionEntitiesPtr &entities, bool is_in_order = false)
{
    for (const ExtrusionEntity *entity : entities) {
        if (auto *in_order = dynamic_cast<const ExtrusionEntityCollection*>(entity)) {
            if (!in_order->no_sort)
                throw std::logic_error("lines of supports that need no order are not in a collection");

            if (!is_in_order)
                printf("in-order\n");

            print(in_order->entities, true);

            if (!is_in_order)
                printf("end\n");
        } else if (auto *pieces = dynamic_cast<const ExtrusionMultiPath*>(entity)) {
            for (size_t i = 0; i < pieces->paths.size(); ++ i)
                print(pieces->paths[i], i, pieces->paths.size());
        } else if (auto *loop = dynamic_cast<const ExtrusionLoop*>(entity))
            print(loop->paths.at(0), 0, loop->paths.size(), "loop/");
        else
            print(dynamic_cast<const ExtrusionPath&>(*entity), 0, 1);
    }
}

static void generate(PrintObject &object, const char *heading)
{
    double height = object.m_layers.back()->print_z - object.m_slicing_params.object_print_z_min;
    object.m_slicing_params = SlicingParameters::create_from_config(object.print()->config(), object.config(), height,
                                                                    { 0 }, Vec3d::Ones());

    if (is_tree(object.config().support_type)) {
        bool is_organic = SupportParameters(object).support_style == smsTreeOrganic;
        (is_organic ? make_organic_supports : make_branches)(object, heading);

        return;
    }

    // As in generate().
    PrintObjectSupportMaterial   supports(&object, object.m_slicing_params);
    const SlicingParameters     &slicing = supports.m_slicing_params;
    SupportGeneratorLayerStorage storage;
    std::vector<Polygons>        covered = supports.buildplate_covered(object);
    SupportGeneratorLayersPtr    top     = supports.top_contact_layers(object, covered, storage);

    if (top.empty())
        return;

    std::vector<Polygons>     areas;
    SupportGeneratorLayersPtr bottom  = supports.bottom_contact_layers_and_layer_support_areas(object, top, covered, storage, areas);
    SupportGeneratorLayersPtr between = supports.raft_and_intermediate_support_layers(object, bottom, top, storage);
    supports.trim_support_layers_by_object(object, top, slicing.gap_support_object, slicing.gap_object_support,
                                           supports.m_support_params.gap_xy);
    supports.generate_base_layers(object, bottom, top, between, areas);
    supports.trim_top_contacts_by_bottom_contacts(object, bottom, top);

    if (heading) {
        print_support_layers("top", top, heading);
        print_support_layers("bottom", bottom, heading);
        print_support_layers("between", between, heading);
    }

    // Where build.sh leaves out a gap of nothing but rounding, the layer above it has no height, which would end in an
    // exception.
    for (SupportGeneratorLayersPtr *layers : {&top, &bottom, &between})
        layers->erase(std::remove_if(layers->begin(), layers->end(),
                                     [](const SupportGeneratorLayer *layer) { return layer->height <= EPSILON; }),
                      layers->end());

    const SupportParameters  &params = supports.m_support_params;
    SupportGeneratorLayersPtr none;

    auto [dense, base_dense] = generate_interface_layers(object.config(), params, bottom, top, none, none, between, storage);
    SupportGeneratorLayersPtr raft = generate_raft_base(object, params, slicing, top, dense, base_dense, between, storage);

    generate_support_layers(object, raft, bottom, top, between, dense, base_dense);
    generate_support_toolpaths(object.support_layers(), object.config(), params, slicing, raft, bottom, top, between,
                               dense, base_dense);
}

void make_supports(PrintObject &object, const char *heading, size_t index)
{
    // How large the model is matters to some trees, and to nothing else that the reference does.
    Vec3crd size = object.m_size;
    std::istringstream(job_text.text("size", index)) >> object.m_size.x() >> object.m_size.y();

    for (Layer *layer : object.m_layers)
        layer->get_region(0)->raw_slices = layer->lslices;

    // One that has nothing painted on it.
    ModelObject *model = object.m_model_object;
    object.m_model_object = static_cast<ModelObject*>(calloc(1, sizeof(ModelObject)));
    generate(object, heading);
    object.m_model_object = model;
    object.m_size = size;
}

void print_support_areas(const std::vector<ExPolygons> &layers, const std::vector<double> &numbers, const char *heading)
{
    PrintObject &object = *make_filled_print(layers, numbers).object;

    for (Layer *layer : object.m_layers) {
        layer->make_fills(nullptr);

        for (const ExPolygon &island : layer->lslices)
            layer->lslices_bboxes.emplace_back(get_extents(island));
    }

    make_supports(object, heading);

    for (const SupportLayer *layer : object.support_layers()) {
        printf("%sprinted/%llx/%llx\n", heading, bits(layer->print_z), bits(layer->height));

        for (const ExPolygon &island : layer->support_islands)
            print("covered", to_polygons(island));

        for (const ExPolygon &area : layer->base_areas)
            print("covered", to_polygons(area));

        print(layer->support_fills.entities);
    }
}
