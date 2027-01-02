// SPDX-License-Identifier: AGPL-3.0-only
// Reads and writes 3MF files with OrcaSlicer's own code, for the port to be compared with. Never shipped.
//
//   project read <file.3mf>              what is in it, as text
//   project write <number> <file.3mf>    a project made up from the number

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <random>

#include <boost/filesystem.hpp>
#include <boost/log/core.hpp>

#include "libslic3r/Format/bbs_3mf.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/TriangleMesh.hpp"
#include "libslic3r/TriangleSelector.hpp"

using namespace Slic3r;

static uint64_t hash(const void *data, size_t size)
{
    uint64_t hash = 0xcbf29ce484222325;

    for (size_t i = 0; i < size; ++i)
        hash = (hash ^ ((const unsigned char *) data)[i]) * 0x100000001b3;

    return hash;
}

static void print_bits(double value)
{
    value += 0.0; // No zero has a sign.
    uint64_t bits;
    std::memcpy(&bits, &value, sizeof bits);
    std::printf(" %016llx", (unsigned long long) bits);
}

// As PartPlateList does, which is not in the library: how far each plate is from the first, and the first plate whose box
// meets that of an instance.
struct Places
{
    BoundingBoxf3      bed;
    std::vector<Vec2d> shifts;

    Places(const DynamicPrintConfig &config, size_t count)
    {
        const BoundingBoxf  area(config.option<ConfigOptionPoints>("printable_area")->values);
        const double        height = config.opt_float("printable_height");
        const float         value = std::sqrt(float(count)), rounded = std::round(value);
        const int           columns = value > rounded ? int(rounded) + 1 : int(rounded);
        const int           width = int(area.size().x()), depth = int(area.size().y());

        bed = {{area.min.x() - EPSILON, area.min.y() - EPSILON, -EPSILON},
            {area.max.x() + EPSILON, area.max.y() + EPSILON, height + EPSILON}};

        for (int plate = 0; plate < int(count); ++plate)
            shifts.emplace_back((plate % columns) * (width * (1. + 1. / 5.)), -(plate / columns) * (depth * (1. + 1. / 5.)));
    }

    int of(const ModelObject &object, size_t copy) const
    {
        const BoundingBoxf3 box = object.instance_convex_hull_bounding_box(copy);

        for (size_t plate = 0; plate < shifts.size(); ++plate) {
            BoundingBoxf3 moved = bed;
            moved.translate(shifts[plate].x(), shifts[plate].y(), 0.);

            if (moved.intersects(box))
                return int(plate);
        }

        return -1;
    }
};

static int read(const char *path, const std::string &temporary)
{
    Model model;
    model.set_backup_path(temporary);

    DynamicPrintConfig config;
    ConfigSubstitutionContext substitutions(ForwardCompatibilitySubstitutionRule::EnableSilent);
    PlateDataPtrs plates;
    std::vector<Preset *> presets;
    bool is_bbl = false, is_orca = false;
    Semver version;

    if (!load_bbs_3mf(path, &config, &substitutions, &model, &plates, &presets, &is_bbl, &is_orca, &version, nullptr,
            LoadStrategy::LoadModel | LoadStrategy::LoadConfig) || model.objects.empty()) {
        std::puts("error");

        return 0;
    }

    std::vector<std::string> on_plates(std::max<size_t>(plates.size(), 1));
    const bool               has_bed = (is_bbl || is_orca) && config.has("printable_area") && config.has("printable_height");

    for (ModelObject *object : model.objects) {
        // As Plater::load_files() does, which is not in the library.
        std::vector<double> heights;

        for (const ModelInstance *instance : object->instances)
            heights.push_back(instance->get_offset().z());

        object->ensure_on_bed(is_bbl || is_orca);

        if (has_bed) {
            const Places places(config, on_plates.size());
            const size_t index = std::find(model.objects.begin(), model.objects.end(), object) - model.objects.begin();

            for (size_t i = 0; i < object->instances.size(); ++i)
                if (const int plate = places.of(*object, i); plate >= 0)
                    on_plates[plate] += " " + std::to_string(index) + "/" + std::to_string(i);
        }

        for (size_t i = 0; i < heights.size(); ++i) {
            Vec3d moved = object->instances[i]->get_offset();
            std::swap(heights[i], moved.z());
            heights[i] -= moved.z();
            object->instances[i]->set_offset(moved);
        }

        size_t number = 0;

        for (const ModelInstance *instance : object->instances) {
            std::printf("copy %d", int(instance->printable));

            for (const ModelVolume *volume : object->volumes) {
                const Transform3d    place = instance->get_matrix() * volume->get_matrix();
                indexed_triangle_set mesh  = volume->mesh().its;
                std::printf(" | %d %zu %zu %016llx", int(volume->type()), mesh.vertices.size(), mesh.indices.size(),
                    (unsigned long long) hash(mesh.indices.data(), mesh.indices.size() * 12));

                for (stl_vertex &vertex : mesh.vertices)
                    vertex += stl_vertex(0.f, 0.f, 0.f);

                std::printf(" %016llx", (unsigned long long) hash(mesh.vertices.data(), mesh.vertices.size() * 12));

                for (int row = 0; row < 3; ++row)
                    for (int column = 0; column < 4; ++column)
                        print_bits(place(row, column));

                for (size_t i = 0; i < mesh.indices.size(); ++i)
                    if (std::string text = volume->supported_facets.get_triangle_as_string(int(i)); !text.empty())
                        std::printf(" %zu:%s", i, text.c_str());

                for (size_t i = 0; i < mesh.indices.size(); ++i)
                    if (std::string text = volume->seam_facets.get_triangle_as_string(int(i)); !text.empty())
                        std::printf(" seam %zu:%s", i, text.c_str());
            }

            for (const BrimPoint &ear : object->brim_points)
                std::printf(" ear %.6g %.6g %.6g %.6g", ear.pos.x(), ear.pos.y(), ear.pos.z(), ear.head_front_radius);

            std::printf(" rise %.5f\n", std::round(heights[number++] * 1e5) / 1e5 + 0.0);
        }
    }

    for (const PlateData *plate : plates) {
        std::printf("plate %s", plate->plate_name.c_str());

        for (const auto &[object, copy] : plate->obj_inst_map)
            std::printf(" %d/%d", object, copy.first);

        for (const char *key : {"curr_bed_type", "print_sequence", "spiral_mode", "skirt_start_angle"})
            if (plate->config.has(key))
                std::printf(" %s=%s", key, plate->config.opt_serialize(key).c_str());

        std::puts("");
    }

    if (has_bed)
        for (size_t plate = 0; plate < on_plates.size(); ++plate)
            std::printf("on %zu%s\n", plate, on_plates[plate].c_str());

    for (const std::string &key : config.keys())
        std::printf("setting %s = %s\n", key.c_str(), escape_string_cstyle(config.opt_serialize(key)).c_str());

    return 0;
}

static int write(unsigned number, const char *path, const std::string &temporary)
{
    std::mt19937 random(number);
    auto below = [&random](int count) { return int(random() % count); };
    auto between = [&random](double low, double high) { return low + (high - low) * (random() / 4294967296.0); };

    Model model;
    model.set_backup_path(temporary);

    DynamicPrintConfig config = DynamicPrintConfig::full_print_config();
    const double       width = between(100, 300), depth = between(100, 300), left = below(2) ? 0 : between(-150, 20);
    const double       right = left + width;

    auto corner = [](double x, double y) { return std::to_string(x) + "x" + std::to_string(y); };

    config.set_deserialize_strict("printable_area",
        corner(left, 0) + "," + corner(right, 0) + "," + corner(right, depth) + "," + corner(left, depth));

    PlateDataPtrs plates;
    const int     count = below(3) ? 1 + below(10) : 1;
    const Places  places(config, count);

    for (int index = 0; index < count; ++index) {
        PlateData *plate = new PlateData();
        plate->plate_index = index;
        plate->plate_name  = below(2) ? "No. " + std::to_string(index) + " & <best>" : "";
        plates.push_back(plate);

        if (below(3) == 0)
            plate->config.set_key_value("curr_bed_type", new ConfigOptionEnum<BedType>(BedType(below(7))));

        if (below(3) == 0)
            plate->config.set_key_value("print_sequence", new ConfigOptionEnum<PrintSequence>(PrintSequence(below(2))));

        if (below(3) == 0)
            plate->config.set_key_value("spiral_mode", new ConfigOptionBool(below(2) == 1));

        if (below(3) == 0)
            plate->config.set_key_value("skirt_start_angle", new ConfigOptionFloat(below(361) - 180));
    }

    for (int objects = 1 + below(4); objects > 0; --objects) {
        ModelObject *object = model.add_object();
        object->name = "Object \"" + std::to_string(objects) + "\" & more";

        for (int parts = 1 + below(4); parts > 0; --parts) {
            TriangleMesh mesh;

            switch (below(3)) {
            case 0: mesh = make_cube(between(1, 40), between(1, 40), between(1, 40)); break;
            case 1: mesh = make_cylinder(between(1, 20), between(1, 40), 0.3); break;
            default: mesh = make_sphere(between(1, 20), 0.4);
            }

            mesh.translate(float(between(-50, 50)), float(between(-50, 50)), float(between(-50, 50)));
            ModelVolume *volume = object->add_volume(std::move(mesh));
            volume->name = "Part " + std::to_string(parts);

            // The first is always a model.
            if (object->volumes.size() > 1)
                volume->set_type(ModelVolumeType(below(int(ModelVolumeType::PRECISE_SEAM_NEUTRAL) + 1)));

            if (below(2)) {
                volume->set_rotation({between(-3, 3), between(-3, 3), between(-3, 3)});
                volume->set_scaling_factor({between(0.3, 2), between(0.3, 2), between(0.3, 2)});
            }

            if (below(4) == 0)
                volume->set_mirror({-1, 1, 1});

            for (FacetsAnnotation *painted : { &volume->supported_facets, &volume->seam_facets }) {
                if (!volume->is_model_part() && !volume->is_negative_volume() || below(2))
                    continue;

                TriangleSelector selector(volume->mesh());

                for (int spots = 1 + below(4); spots > 0; --spots) {
                    int   facet  = below(int(volume->mesh().its.indices.size()));
                    Vec3f center = volume->mesh().its.vertices[volume->mesh().its.indices[facet](0)];
                    Transform3d still = Transform3d::Identity();
                    TriangleSelector::ClippingPlane plane;
                    auto cursor = TriangleSelector::SinglePointCursor::cursor_factory(center, center + Vec3f(0, 0, 50),
                        float(between(0.5, 8)), TriangleSelector::CursorType::SPHERE, still, plane);
                    selector.select_patch(facet, std::move(cursor), EnforcerBlockerType(1 + below(2)), still, true);
                }

                painted->set(selector);
            }
        }

        object->auto_drop = below(4) != 0;

        // Most are at the bed or reach below it.
        const double lowest = below(2) ? -60 : 0;

        for (int copies = 1 + below(3); copies > 0; --copies) {
            ModelInstance *instance = object->add_instance();
            const int plate = below(count);
            // Some are between two plates, and some beside all.
            instance->set_offset({places.shifts[plate].x() + between(left - 40, right + 40),
                places.shifts[plate].y() + between(-40, depth + 40), between(lowest, 40)});
            instance->printable = below(5) != 0;

            if (below(2)) {
                instance->set_rotation({between(-3, 3), between(-3, 3), between(-3, 3)});
                instance->set_scaling_factor({between(0.3, 2), between(0.3, 2), between(0.3, 2)});
            }

            if (below(4) == 0)
                instance->set_mirror({1, -1, 1});

            plates[plate]->objects_and_instances.emplace_back(int(model.objects.size()) - 1, int(object->instances.size()) - 1);
        }

        for (int ears = below(4); ears > 0; --ears)
            object->brim_points.emplace_back(float(between(-20, 20)), float(between(-20, 20)), 0.f, float(between(1, 9)));
    }

    config.set_deserialize_strict("layer_height", std::to_string(0.1 + 0.01 * below(15)));
    config.set_deserialize_strict("enable_support", below(2) ? "1" : "0");
    config.set_deserialize_strict("machine_start_gcode", "G28 ; \"home\"\\nM117 a;b\\tc");

    StoreParams params;
    params.path            = path;
    params.model           = &model;
    params.config          = &config;
    params.plate_data_list = plates;
    params.strategy        = SaveStrategy::Zip64 | SaveStrategy::Silence;

    // Everything in one file, as it once was, or each object in its own.
    if (below(2))
        params.strategy = params.strategy | SaveStrategy::SplitModel;

    return store_bbs_3mf(params) ? 0 : 1;
}

int main(int count, char **arguments)
{
    boost::log::core::get()->set_logging_enabled(false);
    const auto temporary = boost::filesystem::temp_directory_path() / boost::filesystem::unique_path("crab-%%%%%%%%");
    boost::filesystem::create_directories(temporary);
    set_temporary_dir(temporary.string());
    int result = 2;

    try {
        if (count == 3 && !std::strcmp(arguments[1], "read"))
            result = read(arguments[2], (temporary / "model").string());
        else if (count == 4 && !std::strcmp(arguments[1], "write"))
            result = write(unsigned(std::atoi(arguments[2])), arguments[3], (temporary / "model").string());
    } catch (const std::exception &problem) {
        std::puts("error");
        std::cerr << problem.what() << "\n";
        result = 0;
    }

    std::fflush(stdout);
    boost::system::error_code ignored;
    boost::filesystem::remove_all(temporary, ignored);
    std::_Exit(result);
}
