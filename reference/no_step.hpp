// SPDX-License-Identifier: AGPL-3.0-only
// Declares what other headers use of OrcaSlicer's Format/STEP.hpp, without OpenCASCADE.
#ifndef slic3r_Format_STEP_hpp_
#define slic3r_Format_STEP_hpp_
#include <functional>
#include <string>
#include <boost/filesystem.hpp>

namespace fs = boost::filesystem;

namespace Slic3r {
typedef std::function<void(int load_stage, int current, int total, bool& cancel)> ImportStepProgressFn;
typedef std::function<void(bool isUtf8)> StepIsUtf8Fn;
class Step;
}
#endif
