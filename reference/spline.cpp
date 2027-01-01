// SPDX-License-Identifier: AGPL-3.0-only

// OrcaSlicer's curve through the seams, where Eigen adds up one number after the other. The order in which it does so
// otherwise depends on how many the processor takes at once, and the port has one order for all. Only this file is
// built that way, and everything in it has names of its own, so that nothing of it gets into the rest.

#define EIGEN_DONT_VECTORIZE
#define Eigen  EigenInOrder
#define Slic3r Slic3rInOrder

#include "libslic3r/Geometry/Curves.hpp"

std::vector<float> fit_in_order(const float (*places)[2], const std::vector<float> &heights,
                                const std::vector<float> &weights, size_t segments)
{
    std::vector<Slic3r::Vec2f> observations;

    for (size_t i = 0; i < heights.size(); ++ i)
        observations.emplace_back(places[i][0], places[i][1]);

    auto               curve = Slic3r::Geometry::fit_cubic_bspline(observations, heights, weights, segments);
    std::vector<float> result;

    for (Eigen::Index column = 0; column < curve.coefficients.cols(); ++ column) {
        result.push_back(curve.coefficients(0, column));
        result.push_back(curve.coefficients(1, column));
    }

    return result;
}
