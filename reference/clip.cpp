// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own Clipper, offsets, surfaces and walls on cases from the conformance tool and prints the results. Never shipped.

#include <cstdio>
#include <cstdlib>
#include <sys/wait.h>
#include <unistd.h>
#include <boost/log/core.hpp>
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/ExPolygon.hpp"
#include "surfaces.hpp"
#include "walls.hpp"

using namespace Slic3r;

static double number()
{
    double value;
    if (scanf("%lf", &value) != 1)
        exit(2);
    return value;
}

// A number that is no count means that the input was read out of step. Making room for it could take all memory.
static size_t count()
{
    double value = number();
    if (!(value >= 0 && value <= 100000))
        exit(3);
    return size_t(value);
}

static Polygons polygons()
{
    Polygons result;
    result.resize(count());
    for (Polygon &polygon : result) {
        polygon.points.resize(count());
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
    // The log would go to standard output, among the results.
    boost::log::core::get()->set_logging_enabled(false);

    for (size_t cases = count(); cases > 0; -- cases) {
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
        if (kind >= 9) {
            std::vector<double> settings(WALL_NUMBERS);
            for (double &value : settings)
                value = number();
            // It gives up on lines without any width, and now and then it crashes: then only this case is lost.
            fflush(stdout);
            pid_t child = kind == 10 ? fork() : -1;
            try {
                if (child <= 0)
                    print_walls({ regions, union_ex(clip, rule), regions }, settings, "");
            } catch (const std::exception &) {
                // Not even ended the usual way, which would move on in the input for both.
                _exit(1);
            }
            if (child == 0) {
                fflush(stdout);
                _exit(0);
            }
            int status = 0;
            if (child > 0 && (waitpid(child, &status, 0) != child || status != 0))
                printf("failed\n");
            continue;
        }
        if (kind == 8) {
            print_surfaces({ regions, union_ex(clip, rule), regions },
                           { (std::abs(double(delta1)) + 1) * 1e-6, (std::abs(double(delta2)) + 1) * 1e-6, int(op),
                             corner == 2, corner > 0, -1 }, "");
            continue;
        }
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
