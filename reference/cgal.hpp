// SPDX-License-Identifier: AGPL-3.0-only
// The little that OrcaSlicer's VoronoiUtilsCgal.cpp uses of CGAL, which is large and need not be installed for it.
// Which way a turn goes is exact here, as it is there. Never shipped.

#pragma once

#include <cmath>
#include <boost/multiprecision/cpp_int.hpp>

namespace CGAL {

enum Orientation { RIGHT_TURN = -1, COLLINEAR = 0, LEFT_TURN = 1 };
inline Orientation opposite(Orientation orientation) { return Orientation(-orientation); }

// A rounded number with how far off it may be.
struct Interval_nt_advanced {
    double value, error;
    Interval_nt_advanced(double value, double error = 0) : value(value), error(error) {}
    static Interval_nt_advanced rounded(double value, double error) { return {value, error * (1 + 0x1p-50) + std::abs(value) * 0x1p-52 + 0x1p-1000}; }
    friend Interval_nt_advanced operator+(Interval_nt_advanced a, Interval_nt_advanced b) { return rounded(a.value + b.value, a.error + b.error); }
    friend Interval_nt_advanced operator-(Interval_nt_advanced a, Interval_nt_advanced b) { return rounded(a.value - b.value, a.error + b.error); }
    friend Interval_nt_advanced operator*(Interval_nt_advanced a, Interval_nt_advanced b)
    {
        return rounded(a.value * b.value, std::abs(a.value) * b.error + std::abs(b.value) * a.error + a.error * b.error);
    }
    Interval_nt_advanced operator-() const { return {-value, error}; }
    bool is_sure() const { return std::abs(value) > error; }
};
using MP_Float = boost::multiprecision::number<boost::multiprecision::cpp_rational_backend, boost::multiprecision::et_off>;

inline bool        is_sure(const Interval_nt_advanced &number) { return number.is_sure(); }
inline bool        is_sure(const MP_Float &) { return true; }
inline Orientation sign_of(const Interval_nt_advanced &number) { return Orientation((number.value > 0) - (number.value < 0)); }
inline Orientation sign_of(const MP_Float &number) { return Orientation((number > 0) - (number < 0)); }

// Whether the last sign was sure.
inline thread_local bool was_sure;
template<typename T> Orientation sign(const T &number) { was_sure = is_sure(number); return sign_of(number); }

template<typename T> struct Vector {
    T dx, dy;
    const T &x() const { return dx; }
    const T &y() const { return dy; }
    Vector operator*(const T &factor) const { return {dx * factor, dy * factor}; }
    Vector operator-(const Vector &other) const { return {dx - other.dx, dy - other.dy}; }
    Vector perpendicular(Orientation orientation) const { return orientation == LEFT_TURN ? Vector{-dy, dx} : Vector{dy, -dx}; }
};
template<typename T> struct Place {
    T px, py;
    Vector<T> operator-(const Place &other) const { return {px - other.px, py - other.py}; }
};
template<typename T> T scalar_product(const Vector<T> &a, const Vector<T> &b) { return a.dx * b.dx + a.dy * b.dy; }

template<typename T> struct Simple_cartesian {
    using RT = T;
    using Point_2 = Place<T>;
    using Vector_2 = Vector<T>;
    using Orientation = CGAL::Orientation;
};
template<typename From, typename To> struct Cartesian_converter {
    using T = typename To::RT;
    Place<T> operator()(const Place<double> &point) const { return {T(point.px), T(point.py)}; }
    Orientation operator()(Orientation orientation) const { return orientation; }
};

// Exact where the quick one is not sure.
template<typename Exact, typename Quick, typename ToExact, typename ToQuick> struct Filtered_predicate {
    template<typename ...Arguments> Orientation operator()(const Arguments &...arguments) const
    {
        Orientation quick = Quick()(ToQuick()(arguments)...);
        return was_sure ? quick : Exact()(ToExact()(arguments)...);
    }
};

template<typename T> struct TurnOf {
    Orientation operator()(const Place<T> &p, const Place<T> &q, const Place<T> &r) const
    {
        Vector<T> a = q - p, b = r - p;
        return CGAL::sign(a.dx * b.dy - a.dy * b.dx);
    }
};
inline Orientation orientation(const Place<double> &p, const Place<double> &q, const Place<double> &r)
{
    using K = Simple_cartesian<double>;
    using E = Simple_cartesian<MP_Float>;
    using Q = Simple_cartesian<Interval_nt_advanced>;

    return Filtered_predicate<TurnOf<MP_Float>, TurnOf<Interval_nt_advanced>, Cartesian_converter<K, E>, Cartesian_converter<K, Q>>{}(p, q, r);
}

} // namespace CGAL
