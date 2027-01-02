// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own functions that split an object into regions. Never shipped.

#include "open_classes.hpp"
#include "libslic3r/BeltTransform.hpp"
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "job.hpp"
#include "parts.hpp"

using namespace Slic3r;

namespace Slic3r {
PrintRegionConfig region_config_from_model_volume(const PrintRegionConfig &, const DynamicPrintConfig *,
                                                  const ModelVolume &, size_t, std::vector<int> &);
#include "object_regions.inc"
}

// None has a material of its own.
ModelMaterial *ModelVolume::material() const { return nullptr; }

// A part is its kind, how many settings, corners and triangles it has, where it is, and then those: each setting is its
// name and its value, with ~ for spaces.
static void add_part(ModelObject &model, const std::string &text)
{
    std::istringstream words(text);
    std::string        kind;
    size_t             settings, corners, triangles;
    Transform3d        place = Transform3d::Identity();
    words >> kind >> settings >> corners >> triangles;

    auto number = [&] {
        std::string word;
        words >> word;

        return word;
    };

    for (int row = 0; row < 3; ++ row)
        for (int column = 0; column < 4; ++ column)
            place.matrix()(row, column) = std::stod(number());

    // It can only be made from a whole model. The steps here use nothing but these members; the rest is all zeros.
    ModelVolume &volume = *static_cast<ModelVolume*>(calloc(1, sizeof(ModelVolume)));
    new (&volume.config) ModelConfigObject();
    new (&volume.m_transformation) Geometry::Transformation(place);
    volume.object  = &model;
    volume.m_id.id = 1000 + model.volumes.size();
    volume.m_type  = kind == "solid" ? ModelVolumeType::MODEL_PART :
                     kind == "negative" ? ModelVolumeType::NEGATIVE_VOLUME : ModelVolumeType::PARAMETER_MODIFIER;

    ConfigSubstitutionContext substitutions(ForwardCompatibilitySubstitutionRule::Disable);

    for (size_t i = 0; i < settings; ++ i) {
        std::string name = number(), value = number();
        std::replace(value.begin(), value.end(), '~', ' ');
        volume.config.m_data.set_deserialize(name, value, substitutions);
    }

    indexed_triangle_set mesh;

    for (size_t i = 0; i < corners; ++ i) {
        float x = std::stof(number()), y = std::stof(number()), z = std::stof(number());
        mesh.vertices.emplace_back(x, y, z);
    }

    for (size_t i = 0; i < triangles; ++ i) {
        int a = std::stoi(number()), b = std::stoi(number()), c = std::stoi(number());
        mesh.indices.emplace_back(a, b, c);
    }

    volume.m_mesh = std::make_shared<const TriangleMesh>(std::move(mesh));
    model.volumes.push_back(&volume);
}

SplitObject split_object(const std::vector<float> &heights, const MeshSlicingParamsEx &params,
                         const PrintConfig &print, const PrintObjectConfig &object, const PrintRegionConfig &region,
                         size_t from, size_t to)
{
    ModelObject &model = *static_cast<ModelObject*>(calloc(1, sizeof(ModelObject)));
    new (&model.config) ModelConfigObject();

    const std::vector<std::string> &texts = job_text.texts["part"];

    for (size_t i = from; i < std::min(to, texts.size()); ++ i)
        add_part(model, texts[i]);

    PrintObjectConfig own = object;
    own.slice_closing_radius.value = params.closing_radius;

    std::vector<int>    variants;
    LayerRanges         ranges({}, 1.);
    PrintObjectRegions *regions = generate_print_object_regions(nullptr, model.volumes, ranges, region, params.trafo, 1,
                                                                0.f, {}, variants, false);

    std::vector<VolumeSlices> slices =
        slice_volumes_inner(print, own, params.trafo, model.volumes, regions->layer_ranges, heights, [] {});

    PrintObject &print_object = *static_cast<PrintObject*>(calloc(1, sizeof(PrintObject)));

    return { regions, slices_to_regions(print, print_object, model.volumes, *regions, heights, std::move(slices), true, [] {}), &model };
}

static void print_points(const char *kind, const Polygon &polygon)
{
    printf("%s", kind);

    for (const Point &point : polygon.points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

void print_regions(const std::vector<float> &heights, const MeshSlicingParamsEx &params, const char *heading)
{
    FullPrintConfig usual;
    usual.resolution.value = params.resolution > 0. ? 0.01 : 0.;
    SplitObject split = split_object(heights, params, usual, usual, usual);

    for (size_t layer = 0; layer < heights.size(); ++ layer) {
        printf("%s", heading);

        for (size_t region = 0; region < split.slices.size(); ++ region)
            for (const ExPolygon &area : split.slices[region][layer]) {
                print_points(("region/" + std::to_string(region)).c_str(), area.contour);

                for (const Polygon &hole : area.holes)
                    print_points("hole", hole);
            }
    }
}
