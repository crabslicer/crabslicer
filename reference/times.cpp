// SPDX-License-Identifier: AGPL-3.0-only
// Runs OrcaSlicer's own GCodeProcessor on G-code from the conformance tool, and gives every move with its time. Never
// shipped.

#include "open_classes.hpp"
#include <boost/log/core.hpp>
#include "libslic3r/GCode/GCodeProcessor.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/Utils.hpp"
#include "job.hpp"

using namespace Slic3r;

JobText job_text;

// What is only used to write times into a file, and to warn about nozzles that are too soft.
namespace Slic3r {
const std::string PrintStatistics::FilamentUsedGMask, PrintStatistics::TotalFilamentUsedGMask,
    PrintStatistics::FilamentUsedCm3Mask, PrintStatistics::FilamentUsedMmMask, PrintStatistics::FilamentCostMask,
    PrintStatistics::TotalFilamentCostMask;
int Print::get_hrc_by_nozzle_type(const NozzleType &) { return 0; }
void PrintBase::status_update_warnings(int, PrintStateBase::WarningLevel, const std::string &, const PrintObjectBase *,
                                       PrintStateBase::SlicingNotificationType) {}
std::error_code rename_file(const std::string &, const std::string &) { return {}; }
}

static void write(float value) { fwrite(&value, sizeof value, 1, stdout); }

int main(int argc, char **argv)
{
    std::ifstream file(argc == 2 ? argv[1] : "", std::ios::binary);
    if (!file)
        return 2;

    boost::log::core::get()->set_logging_enabled(false);

    // Lines of a setting and its value, an empty line, and then the G-code.
    for (std::string line; std::getline(file, line) && !line.empty(); ) {
        size_t      tab = line.find('\t');
        std::string text;
        if (tab == std::string::npos || !unescape_string_cstyle(line.substr(tab + 1), text))
            return 2;
        job_text.settings.emplace_back(line.substr(0, tab), text);
    }
    std::string gcode((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());

    PrintConfig &config = *new PrintConfig();
    apply_job_settings(config);

    // The comments of printers other than Bambu Lab's.
    GCodeProcessor::s_IsBBLPrinter = false;
    GCodeProcessor &processor = *new GCodeProcessor();
    processor.apply_config(config);
    // OrcaSlicer never sets this one before it is used.
    processor.m_pressure_advance = 0.f;
    // It looks at the move before the first, too. This one is at the origin.
    processor.m_result.moves.emplace_back();
    processor.process_buffer(gcode);
    processor.finalize(false);

    const auto normal = PrintEstimatedStatistics::ETimeMode::Normal;
    write(processor.get_time(normal));
    write(processor.get_prepare_time(normal));
    write(processor.get_first_layer_time(normal));

    const auto &moves = processor.get_result().moves;
    for (size_t i = 1; i < moves.size(); ++ i) {
        const GCodeProcessorResult::MoveVertex &move = moves[i];
        // All of these fit a float exactly, but for the line of very long files.
        for (float value : { float(move.gcode_id), float(move.type), float(move.extrusion_role), float(move.layer_id),
                             float(move.internal_only), move.position.x(), move.position.y(), move.position.z(),
                             move.delta_extruder, move.feedrate, move.width, move.height, move.mm3_per_mm,
                             move.fan_speed, move.temperature, move.pressure_advance, move.acceleration, move.jerk,
                             move.time[0], move.actual_feedrate })
            write(value);
    }
    fflush(stdout);
    // Nothing is cleaned up.
    _exit(0);
}
