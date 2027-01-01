// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own Clipper, offsets, surfaces, walls and shapes of supports on cases from the conformance tool and prints the results. Never shipped.

#include <cstdio>
#include <cstdlib>
#include <sys/wait.h>
#include <unistd.h>
#include <boost/log/core.hpp>
#include <tbb/global_control.h>
#include <clipper2/clipper.h>
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/ExPolygon.hpp"
#include "supports.hpp"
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

static void print(const char *kind, const Clipper2Lib::Path64 &path)
{
    printf("%s", kind);

    for (const Clipper2Lib::Point64 &point : path)
        printf(" %lld,%lld", (long long) point.x, (long long) point.y);

    printf("\n");
}

static void print(const Clipper2Lib::PolyPath64 &outline)
{
    print("contour", outline.Polygon());

    for (const auto &hole : outline)
        print("hole", hole->Polygon());

    for (const auto &hole : outline)
        for (const auto &island : *hole)
            print(*island);
}

static Clipper2Lib::Paths64 paths(const Polygons &polygons)
{
    Clipper2Lib::Paths64 result;

    for (const Polygon &polygon : polygons) {
        result.emplace_back();

        for (const Point &point : polygon.points)
            result.back().emplace_back(point.x(), point.y());
    }

    return result;
}

int main()
{
    // The log would go to standard output, among the results.
    boost::log::core::get()->set_logging_enabled(false);

    // A forked process has none of the other threads, and would wait for them without end.
    tbb::global_control one_thread(tbb::global_control::max_allowed_parallelism, 1);

    for (size_t cases = count(); cases > 0; -- cases) {
        int   kind   = int(number());
        auto  op     = ClipType(int(number()));
        auto  rule   = PolyFillType(int(number()));
        auto  corner = JoinType(int(number()));
        double limit = number();
        float delta1 = float(number()), delta2 = float(number());
        Polygons subject = polygons(), clip = polygons();

        printf("layer\n");

        if (kind <= 3) {
            // As ClipperUtils.cpp uses it, whose numbers for these are the same as Clipper2's, less one for the operation.
            Clipper2Lib::Clipper64 clipper;
            clipper.PreserveCollinear(kind == 1);

            if (kind == 3)
                clipper.AddOpenSubject(paths(subject));
            else
                clipper.AddSubject(paths(subject));

            clipper.AddClip(paths(clip));
            auto operation = Clipper2Lib::ClipType(int(op) + 1);
            auto filled    = Clipper2Lib::FillRule(int(rule));
            Clipper2Lib::Paths64    closed, open;
            Clipper2Lib::PolyTree64 tree;

            if (! (kind < 2 ? clipper.Execute(operation, filled, closed) : clipper.Execute(operation, filled, tree, open)))
                printf("failed\n");

            for (const Clipper2Lib::Path64 &path : closed)
                print("contour", path);

            for (const auto &outline : tree)
                print(*outline);

            for (const Clipper2Lib::Path64 &path : open)
                print("line", path);

            continue;
        }

        ExPolygons regions = union_ex(subject, rule);

        if (kind == 11) {
            SupportShape shape;
            shape.is_snug     = number() != 0;
            shape.spacing     = number();
            shape.angle       = number();
            shape.line_width  = number();
            shape.growth      = coord_t(number());
            shape.fills_holes = number() != 0;
            print(support_shapes(to_polygons(regions), to_polygons(union_ex(clip, rule)), shape));

            continue;
        }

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
            // How far tops grow, and what else that depends on.
            double expansion[6];

            for (double &value : expansion)
                value = number();

            print_surfaces({ regions, union_ex(clip, rule), regions },
                           { (std::abs(double(delta1)) + 1) * 1e-6, (std::abs(double(delta2)) + 1) * 1e-6, int(op),
                             corner == 2, corner > 0, -1, expansion[0], expansion[1],
                             int(expansion[2]), expansion[3] != 0, expansion[4], expansion[5] }, "");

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
