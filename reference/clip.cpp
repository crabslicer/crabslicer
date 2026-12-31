// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own Clipper and offsets on cases from the conformance tool and prints the results. Never shipped.

#include <cstdio>
#include <cstdlib>
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/ExPolygon.hpp"

using namespace Slic3r;

static double number()
{
    double value;
    if (scanf("%lf", &value) != 1)
        exit(2);
    return value;
}

static Polygons polygons()
{
    Polygons result;
    result.resize(size_t(number()));
    for (Polygon &polygon : result) {
        polygon.points.resize(size_t(number()));
        for (Point &point : polygon.points) {
            point.x() = coord_t(number());
            point.y() = coord_t(number());
        }
    }
    return result;
}

static void print(const char *kind, const Points &points)
{
    printf("%s", kind);
    for (const Point &point : points)
        printf(" %lld,%lld", (long long) point.x(), (long long) point.y());
    printf("\n");
}

static void print(const Polygons &polygons)
{
    for (const Polygon &polygon : polygons)
        print("contour", polygon.points);
}

static void print(const ExPolygons &regions)
{
    for (const ExPolygon &region : regions) {
        print("contour", region.contour.points);
        for (const Polygon &hole : region.holes)
            print("hole", hole.points);
    }
}

static void print(const ClipperLib::PolyNode &outline)
{
    print("contour", outline.Contour);
    for (const ClipperLib::PolyNode *hole : outline.Childs)
        print("hole", hole->Contour);
    for (const ClipperLib::PolyNode *hole : outline.Childs)
        for (const ClipperLib::PolyNode *island : hole->Childs)
            print(*island);
}

int main()
{
    for (int count = int(number()); count > 0; -- count) {
        int   kind   = int(number());
        auto  op     = ClipperLib::ClipType(int(number()));
        auto  rule   = ClipperLib::PolyFillType(int(number()));
        auto  corner = ClipperLib::JoinType(int(number()));
        double limit = number();
        float delta1 = float(number()), delta2 = float(number());
        Polygons subject = polygons(), clip = polygons();

        printf("layer\n");

        if (kind <= 3) {
            ClipperLib::Clipper clipper;
            clipper.StrictlySimple(kind == 1);
            clipper.AddPaths(ClipperUtils::PolygonsProvider(subject), ClipperLib::ptSubject, kind != 3);
            clipper.AddPaths(ClipperUtils::PolygonsProvider(clip), ClipperLib::ptClip, true);
            ClipperLib::Paths    paths;
            ClipperLib::PolyTree tree;
            if (! (kind < 2 ? clipper.Execute(op, paths, rule, rule) : clipper.Execute(op, tree, rule, rule)))
                printf("failed\n");
            for (const ClipperLib::Path &path : paths)
                print("contour", path);
            for (const ClipperLib::PolyNode *outline : tree.Childs)
                print(*outline);
            continue;
        }

        ExPolygons regions = union_ex(subject, rule);
        if (kind == 4)
            print(offset(regions, delta1, corner, limit));
        else if (kind == 5)
            print(offset_ex(regions, delta1, corner, limit));
        else if (kind == 6)
            print(offset2_ex(regions, delta1, delta2, corner, limit));
        else
            for (const ExPolygon &region : regions)
                print(region.simplify(limit));
    }
}
