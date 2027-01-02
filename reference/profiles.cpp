// SPDX-License-Identifier: AGPL-3.0-only
// Reads printer profiles with OrcaSlicer's own PresetBundle, and prints what it made of them. Never shipped.
//
//   profiles definitions          every setting there is, for crates/profiles/src/settings.tsv
//   profiles presets <folder>     every preset of every brand in the folder, with all of its settings
//   profiles prints <folder>      reads from standard input which presets to print with, what is known about each
//                                 print, and G-code and conditions; writes the settings together, and the results

#include <cstdio>
#include <cstring>
#include <iostream>
#include <boost/log/core.hpp>
#include "libslic3r/PlaceholderParser.hpp"
#include "libslic3r/PresetBundle.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/Utils.hpp"

using namespace Slic3r;

namespace Slic3r {
// Only asked for when presets are saved.
const std::string &data_dir() { static const std::string none; return none; }
std::error_code write_file_atomically(const std::string &, std::initializer_list<std::string_view>, bool) { return {}; }
}

static const char *type_name(ConfigOptionType type)
{
    switch (type) {
    case coFloat:            return "float";
    case coFloats:           return "floats";
    case coInt:              return "int";
    case coInts:             return "ints";
    case coString:           return "string";
    case coStrings:          return "strings";
    case coPercent:          return "percent";
    case coPercents:         return "percents";
    case coFloatOrPercent:   return "float_or_percent";
    case coFloatsOrPercents: return "floats_or_percents";
    case coPoint:            return "point";
    case coPoints:           return "points";
    case coPoint3:           return "point3";
    case coBool:             return "bool";
    case coBools:            return "bools";
    case coEnum:             return "enum";
    case coEnums:            return "enums";
    case coPointsGroups:     return "points_groups";
    case coIntsGroups:       return "ints_groups";
    default:                 return "none";
    }
}

static std::string text(const ConfigOption &option)
{
    try {
        return escape_string_cstyle(option.serialize());
    } catch (const std::exception &error) {
        return std::string("!") + error.what();
    }
}

static bool is_in(const std::vector<std::string> &keys, const std::string &key)
{
    return std::find(keys.begin(), keys.end(), key) != keys.end();
}

static void print_definitions()
{
    PresetBundle bundle;
    const DynamicPrintConfig &process  = bundle.prints.default_preset().config;
    const DynamicPrintConfig &filament = bundle.filaments.default_preset().config;
    const DynamicPrintConfig &printer  = bundle.printers.default_preset().config;
    const DynamicPrintConfig &project  = bundle.project_config;
    const auto               &all      = FullPrintConfig::defaults();

    // Where a setting belongs: a process, a filament, a printer, a project. Then how many values it has: one for each
    // variant of the process, the filament or the printer, twice as many, or one for each extruder or filament. And
    // whether an object can have its own, and a part of one.
    printf("# Written by reference/build/profiles definitions. Columns: name, type, flags, the setting that a percentage"
           " is of, names of values, default.\n");

    for (const auto &[key, def] : print_config_def.options) {
        std::string flags;
        auto flag = [&flags](bool is_set, char letter) { if (is_set) flags += letter; };
        const ConfigOption *value = nullptr;

        for (const DynamicPrintConfig *config : { &process, &filament, &printer, &project })
            if (const ConfigOption *option = config->option(key))
                value = option;

        flag(process.has(key), 'p');
        flag(filament.has(key), 'f');
        flag(printer.has(key), 'm');
        flag(project.has(key), 'j');
        flag(all.option(key) != nullptr, 'a');

        if (!value)
            value = all.option(key);

        // Of printing with resin, or of the program itself.
        if (!value)
            continue;

        flag(def.nullable, 'n');
        flag(value->is_vector() && static_cast<const ConfigOptionVectorBase*>(value)->empty(), 'e');
        flag(print_options_with_variant.count(key), 'P');
        flag(filament_options_with_variant.count(key), 'F');
        flag(printer_options_with_variant_1.count(key), 'M');
        flag(printer_options_with_variant_2.count(key), 'D');
        flag(is_in(print_config_def.extruder_option_keys(), key), 'x');
        flag(is_in(print_config_def.filament_option_keys(), key), 'l');
        flag(is_in(filament_extruder_override_keys, key), 'o');
        flag(PrintObjectConfig::defaults().option(key) || PrintRegionConfig::defaults().option(key), 'i');
        flag(PrintRegionConfig::defaults().option(key) != nullptr, 'r');

        std::string names;

        if (def.enum_keys_map && (def.type == coEnum || def.type == coEnums))
            for (const auto &[name, number] : *def.enum_keys_map)
                names += (names.empty() ? "" : "|") + name + "=" + std::to_string(number);

        printf("%s\t%s\t%s\t%s\t%s\t%s\n", key.c_str(), type_name(def.type), flags.c_str(), def.ratio_over.c_str(),
               names.c_str(), text(*value).c_str());
    }
}

static const std::string LIBRARY = "OrcaFilamentLibrary";

static bool load(PresetBundle &into, const char *folder, const std::string &brand, const PresetBundle *base)
{
    into.set_is_validation_mode(false);

    try {
        into.load_vendor_configs_from_json(folder, brand, PresetBundle::LoadSystem,
                                           ForwardCompatibilitySubstitutionRule::EnableSilent, base);

        return true;
    } catch (const std::exception &) {
        printf("error\t%s\n", brand.c_str());

        return false;
    }
}

static void print_presets(const char *folder)
{
    auto print = [](const std::string &brand, const char *kind, const PresetCollection &presets) {
        for (const Preset &preset : presets) {
            if (preset.is_default)
                continue;

            printf("preset\t%s\t%s\t%s\n", brand.c_str(), kind, preset.name.c_str());

            for (const std::string &key : preset.config.keys())
                printf("%s\t%s\n", key.c_str(), text(*preset.config.option(key)).c_str());
        }
    };

    auto print_all = [&](const std::string &brand, const PresetBundle &bundle) {
        print(brand, "process", bundle.prints);
        print(brand, "filament", bundle.filaments);
        print(brand, "machine", bundle.printers);
    };

    PresetBundle shared;

    if (load(shared, folder, LIBRARY, nullptr))
        print_all(LIBRARY, shared);

    std::vector<std::string> brands;

    for (const auto &entry : boost::filesystem::directory_iterator(folder))
        if (entry.path().extension() == ".json" && entry.path().stem() != LIBRARY && entry.path().stem() != "blacklist")
            brands.push_back(entry.path().stem().string());

    std::sort(brands.begin(), brands.end());

    for (const std::string &brand : brands) {
        PresetBundle own;

        if (load(own, folder, brand, &shared))
            print_all(brand, own);
    }
}

static std::string unescaped(const std::string &text)
{
    std::string plain;

    if (!unescape_string_cstyle(text, plain))
        throw std::runtime_error("cannot read " + text);

    return plain;
}

static ConfigOption *new_option(const std::string &type)
{
    if (type == "float")   return new ConfigOptionFloat();
    if (type == "floats")  return new ConfigOptionFloatsNullable();
    if (type == "int")     return new ConfigOptionInt();
    if (type == "ints")    return new ConfigOptionInts();
    if (type == "bool")    return new ConfigOptionBool();
    if (type == "bools")   return new ConfigOptionBoolsNullable();
    if (type == "string")  return new ConfigOptionString();
    if (type == "strings") return new ConfigOptionStrings();
    if (type == "points")  return new ConfigOptionPoints();
    throw std::runtime_error("no such type: " + type);
}

// What Print::apply() makes of the presets, but for the values that a filament has instead of the printer: OrcaSlicer
// forgets to tell placeholders about those that are as its own usual ones.
static void settle(DynamicPrintConfig &config)
{
    config.option("print_settings_id", true);
    config.normalize_fdm_1();
    config.normalize_fdm_2(1, 1);

    if (config.opt_enum<SeamScarfType>("seam_slope_type") != SeamScarfType::None)
        config.set("has_scarf_joint_seam", true);

    int                                        nozzles = 1;
    std::vector<std::vector<NozzleVolumeType>> types;
    bool has_variants = config.support_different_extruders(nozzles);
    int  volume_types = config.get_extruder_nozzle_volume_count(nozzles, types);

    if (nozzles > 1 || has_variants) {
        config.update_values_to_printer_extruders(config, nozzles, volume_types, types, printer_options_with_variant_2, "printer_extruder_id", "printer_extruder_variant", 2);
        config.update_values_to_printer_extruders(config, nozzles, volume_types, types, printer_options_with_variant_1, "printer_extruder_id", "printer_extruder_variant");
        config.update_values_to_printer_extruders(config, nozzles, volume_types, types, print_options_with_variant, "print_extruder_id", "print_extruder_variant");
    }

    std::set<std::string> filament_keys = filament_options_with_variant;
    filament_keys.insert("filament_self_index");

    if (nozzles > 1 || has_variants || config.has_multi_variant_filament()) {
        DynamicPrintConfig original = config;
        config.update_values_to_printer_extruders_for_multiple_filaments(original, nozzles, volume_types, filament_keys, "filament_self_index", "filament_extruder_variant");
    }

    std::vector<int> extruders = config.option<ConfigOptionInts>("filament_map")->values;

    for (int &extruder : extruders)
        -- extruder;

    bool is_cut = config.option<ConfigOptionInt>("enable_long_retraction_when_cut")->value == LongRectrationLevel::EnableFilament;

    for (const std::string &key : print_config_def.extruder_retract_keys()) {
        const ConfigOption *own = config.option("filament_" + key);

        if (own && (is_cut || (key != "long_retractions_when_cut" && key != "retraction_distances_when_cut")))
            config.option(key)->apply_override(own, extruders);
    }
}

static void print_prints(const char *folder)
{
    PresetBundle shared;
    load(shared, folder, LIBRARY, nullptr);
    std::map<std::string, std::unique_ptr<PresetBundle>> brands;

    auto bundle = [&](const std::string &brand) -> PresetBundle& {
        if (brand == LIBRARY)
            return shared;
        std::unique_ptr<PresetBundle> &own = brands[brand];
        if (!own) {
            own = std::make_unique<PresetBundle>();
            load(*own, folder, brand, &shared);
        }
        return *own;
    };

    PresetBundle together;
    together.printers.select_preset(0);
    together.prints.select_preset(0);
    together.filaments.select_preset(0);
    together.filament_presets = { together.filaments.default_preset().name };
    DynamicPrintConfig config, outputs;
    PlaceholderParser parser(&config);
    PlaceholderParser::ContextData memory;
    std::string line;

    while (std::getline(std::cin, line)) {
        std::vector<std::string> words;
        boost::split(words, line, boost::is_any_of("\t"));
        const std::string &command = words.at(0);

        if (command == "print") {
            // A printer, a process and a filament, each after its brand.
            const Preset *printer  = bundle(words.at(1)).printers.find_preset(words.at(2));
            const Preset *process  = bundle(words.at(3)).prints.find_preset(words.at(4));
            const Preset *filament = bundle(words.at(5)).filaments.find_preset(words.at(6));

            if (!printer || !process || !filament)
                throw std::runtime_error("no such presets: " + line);

            auto choose = [](Preset &into, const Preset &preset) { into.config = preset.config; into.filament_id = preset.filament_id; };
            choose(together.printers.get_edited_preset(), *printer);
            choose(together.prints.get_edited_preset(), *process);
            choose(together.filaments.get_edited_preset(), *filament);
            int bed = atoi(printer->config.opt_string("default_bed_type").c_str());
            together.project_config.set_key_value("curr_bed_type", new ConfigOptionEnum<BedType>(bed > 0 ? BedType(bed) : btPEI));
            config = together.full_config(false);
            config.set("print_settings_id", process->name);
            config.set("printer_settings_id", printer->name);
            config.option<ConfigOptionStrings>("filament_settings_id")->values = { filament->name };
            settle(config);
            parser = PlaceholderParser(&config);
            outputs.clear();
            memory.global_config = std::make_unique<DynamicConfig>();
            PresetWithVendorProfile of_printer(*printer, printer->vendor), of_process(*process, process->vendor), of_filament(*filament, filament->vendor);

            printf("print\t%d%d%d\n", is_compatible_with_printer(of_process, of_printer), is_compatible_with_printer(of_filament, of_printer),
                   is_compatible_with_print(of_filament, of_process, of_printer));

            for (const std::string &key : config.keys())
                printf("%s\t%s\n", key.c_str(), text(*config.option(key)).c_str());
        } else if (command == "value" || command == "output") {
            ConfigOption *option = new_option(words.at(2));

            if (!option->deserialize(unescaped(boost::algorithm::join(std::vector<std::string>(words.begin() + 3, words.end()), "\t"))))
                throw std::runtime_error("cannot read " + line);

            if (command == "value")
                parser.set(words.at(1), option);
            else
                outputs.set_key_value(words.at(1), option);
        } else if (command == "fill") {
            try {
                printf("filled\t%s\n", escape_string_cstyle(parser.process(unescaped(line.substr(5)), 0, nullptr, &outputs, &memory)).c_str());
            } catch (const std::exception &error) {
                printf("failed\t%s\n", escape_string_cstyle(error.what()).c_str());
            }
        }
    }
}

int main(int argc, char **argv)
{
    boost::log::core::get()->set_logging_enabled(false);

    if (argc == 2 && !strcmp(argv[1], "definitions"))
        print_definitions();
    else if (argc == 3 && !strcmp(argv[1], "presets"))
        print_presets(argv[2]);
    else if (argc == 3 && !strcmp(argv[1], "prints"))
        print_prints(argv[2]);
    else
        return 2;

    return 0;
}
