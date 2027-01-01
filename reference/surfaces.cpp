// SPDX-License-Identifier: AGPL-3.0-only
// OrcaSlicer's PrintObject::detect_surfaces_type(), as it is, among small stand-ins for the classes it uses. The real
// ones bring in most of the program. Never shipped.

#include <cstdio>
#include <stdexcept>
#include <string>
#include <boost/log/trivial.hpp>
#include <oneapi/tbb/parallel_for.h>
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/Surface.hpp"
#include "surfaces.hpp"

// In a namespace of their own, since walls.cpp uses the real ones.
namespace Slic3r::stand_in {

template<typename T> struct Option {
    T value;
    operator T() const { return value; }
};

enum FlowRole { frExternalPerimeter, frPerimeter, frTopSolidInfill };
enum SupportType { stNormalAuto, stTreeAuto, stNormal };
enum CounterboreHoleBridging { chbNone, chbFilled };
enum class TopSurfaceExpansionDirection { InwardAndOutward, Inward, Outward };
enum ExtraBridgeLayer { eblDisabled, eblExternalBridgeOnly, eblApplyToAll };

static bool        is_auto(SupportType type) { return type != stNormal; }
static std::string log_memory_info() { return {}; }

struct Flow {
    double width, spacing;
    // As in Flow.hpp, where the width is a float.
    coord_t scaled_width() const { return coord_t(scale_(float(width))); }
    coord_t scaled_spacing() const { return coord_t(scale_(float(spacing))); }
};

struct PrintRegionConfig {
    Option<int>                     bottom_shell_layers;
    Option<CounterboreHoleBridging> counterbore_hole_bridging { chbNone };
    Option<int>                     wall_loops;
    Option<double>                  top_surface_expansion { 0 }, top_surface_expansion_margin { 0 };
    Option<TopSurfaceExpansionDirection> top_surface_expansion_direction { TopSurfaceExpansionDirection::InwardAndOutward };
    Option<int>                     top_shell_layers { 1 };
    Option<double>                  top_surface_density { 100 };
    Option<bool>                    only_one_wall_top { false };
};

struct PrintRegion {
    PrintRegionConfig        settings;
    const PrintRegionConfig &config() const { return settings; }
};

struct Slices {
    Surfaces surfaces;
    void     set_type(SurfaceType type) { for (Surface &surface : surfaces) surface.surface_type = type; }
};

struct LayerRegion {
    Slices             slices, fill_surfaces;
    const PrintRegion *m_region;
    Flow               outer, inner, top;

    const PrintRegion &region() const { return *m_region; }
    Flow               flow(FlowRole role) const { return role == frExternalPerimeter ? outer : role == frPerimeter ? inner : top; }
    // The next step, which needs the walls.
    void               slices_to_fill_surfaces_clipped() {}
};

struct Layer {
    std::vector<LayerRegion*> m_regions;
    ExPolygons                lslices;

    const std::vector<LayerRegion*> &regions() const { return m_regions; }
};

struct PrintConfig { Option<bool> spiral_mode; };

struct Print {
    PrintConfig        settings;
    const PrintConfig &config() const { return settings; }
    void               throw_if_canceled() const {}
};

struct ObjectConfig {
    Option<bool>             interface_shells { false };
    Option<double>           support_top_z_distance { 0 };
    Option<SupportType>      support_type { stNormalAuto };
    Option<bool>             bridge_no_support { false };
    Option<int>              support_interface_top_layers { 0 };
    Option<double>           max_bridge_length { 0 };
    Option<bool>             support_critical_regions_only { false };
    Option<ExtraBridgeLayer> enable_extra_bridge_layer { eblDisabled };
};

struct PrintObject {
    Print              *m_print;
    ObjectConfig        m_config;
    std::vector<Layer*> m_layers;
    PrintRegion         m_region;
    bool                m_has_support;
    bool                m_typed_slices { false };

    const Print        *print() const { return m_print; }
    const ObjectConfig &config() const { return m_config; }
    const PrintRegion  &printing_region(size_t) const { return m_region; }
    size_t              num_printing_regions() const { return 1; }
    size_t              layer_count() const { return m_layers.size(); }
    bool                has_support() const { return m_has_support; }
    void                detect_surfaces_type();
};

#include "detect_surfaces_type.inc"

static const char *name(SurfaceType type)
{
    switch (type) {
    case stTop:          return "top";
    case stBottom:       return "bottom";
    case stBottomBridge: return "bridge";
    case stInternal:     return "internal";
    default:             throw std::logic_error("unexpected surface type");
    }
}

static void print(const char *kind, const Points &points)
{
    printf("%s", kind);

    for (const Point &point : points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());

    printf("\n");
}

} // namespace Slic3r::stand_in

using namespace Slic3r;

void print_surfaces(const std::vector<ExPolygons> &layers, const SurfaceSettings &settings, const char *heading)
{
    using namespace Slic3r::stand_in;
    using Slic3r::stand_in::print;

    Print       print_settings { { { settings.vase_bottom_layers >= 0 } } };
    PrintObject object { &print_settings };
    object.m_region.settings.bottom_shell_layers.value = std::max(0, settings.vase_bottom_layers);
    object.m_region.settings.wall_loops.value = settings.walls;
    object.m_region.settings.top_surface_expansion.value = settings.expansion;
    object.m_region.settings.top_surface_expansion_margin.value = settings.expansion_margin;
    object.m_region.settings.top_surface_expansion_direction.value = TopSurfaceExpansionDirection(settings.expansion_direction);
    object.m_region.settings.only_one_wall_top.value = settings.has_one_wall_on_top;
    object.m_has_support = settings.is_fully_supported;
    object.m_config.enable_extra_bridge_layer.value = settings.has_second_bridge_layer ? eblApplyToAll : eblDisabled;

    std::vector<Layer>       storage(layers.size());
    std::vector<LayerRegion> regions(layers.size());

    for (size_t i = 0; i < layers.size(); ++ i) {
        for (const ExPolygon &region : layers[i])
            regions[i].slices.surfaces.emplace_back(stInternal, region);

        regions[i].m_region = &object.m_region;
        regions[i].outer.width = settings.outer_width;
        regions[i].inner.width = settings.inner_width;
        regions[i].inner.spacing = settings.wall_spacing;
        regions[i].top.width = settings.top_width;
        storage[i].m_regions = { &regions[i] };
        storage[i].lslices = layers[i];
        object.m_layers.push_back(&storage[i]);
    }

    object.detect_surfaces_type();

    for (const LayerRegion &region : regions) {
        printf("%s", heading);

        for (const Surface &surface : region.slices.surfaces) {
            print(name(surface.surface_type), surface.expolygon.contour.points);

            for (const Polygon &hole : surface.expolygon.holes)
                print("hole", hole.points);
        }
    }
}
