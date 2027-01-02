// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <map>
#include <string>
#include <vector>
#include "libslic3r/PrintConfig.hpp"

// What a job for a whole print has besides the numbers.
struct JobText
{
    // Values as in a profile, by the names of their settings. They go over what the numbers say.
    std::vector<std::pair<std::string, std::string>> settings;
    // The G-code of the profile, already filled in: "start", "filament_start", "filament_end" and "end", and for each
    // layer "before", "timelapse" and "after".
    std::map<std::string, std::vector<std::string>> texts;

    std::string text(const std::string &name, size_t index = 0) const
    {
        auto found = texts.find(name);
        return found == texts.end() || index >= found->second.size() ? std::string() : found->second[index];
    }
};

extern JobText job_text;

// The model as it was before it was cut, how it was placed for that, and where it was cut.
struct JobModel
{
    indexed_triangle_set mesh;
    Slic3r::Transform3d  place;
    std::vector<float>   heights;
};

extern JobModel job_model;

// Those of the settings that this part of the configuration has.
template<class Config> void apply_job_settings(Config &config)
{
    // Only here do lists of choices know the names of their values.
    Slic3r::DynamicPrintConfig        dynamic;
    Slic3r::ConfigSubstitutionContext substitutions(Slic3r::ForwardCompatibilitySubstitutionRule::Disable);

    for (const auto &[name, text] : job_text.settings)
        if (config.option(name))
            dynamic.set_deserialize(name, text, substitutions);

    config.apply(dynamic, true);
}
