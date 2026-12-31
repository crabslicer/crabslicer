}

std::vector<float> fit_in_order(const float (*places)[2], const std::vector<float> &heights,
                                const std::vector<float> &weights, size_t segments);

namespace Slic3r {
static auto curve_in_order(const std::vector<Vec2f> &places, const std::vector<float> &heights,
                           const std::vector<float> &weights, size_t segments)
{
    std::vector<float> numbers =
        fit_in_order(reinterpret_cast<const float (*)[2]>(places.data()), heights, weights, segments);
    Geometry::PiecewiseFittedCurve<2, float, Geometry::CubicBSplineKernel<float>> curve {};
    curve.start        = heights.front();
    curve.segment_size = (heights.back() - heights.front()) / float(segments);
    curve.coefficients = Eigen::Map<Eigen::MatrixXf>(numbers.data(), 2, numbers.size() / 2);
    return curve;
}
