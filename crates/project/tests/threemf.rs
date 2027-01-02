// SPDX-License-Identifier: AGPL-3.0-only

//! 3MF files as slicers and CAD programs write them, and broken ones.

use std::io::Write;

use crabslicer_mesh::{Color, Transform};
use crabslicer_project::{Bed, Part, PartKind, Project, combined};
use flate2::{Compression, Crc, write::DeflateEncoder};

/// Written by OrcaSlicer's own code, with `reference/project.cpp`.
const WRITTEN: &[u8] = include_bytes!("../../../tests/data/project.3mf");

const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

/// From CrabMesh.
fn zip(files: &[(&str, &str)], is_packed: bool) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());

    for (name, content) in files {
        let mut crc = Crc::new();
        crc.update(content.as_bytes());

        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(content.as_bytes()).unwrap();

        let (method, data) =
            if is_packed { (8u16, deflate.finish().unwrap()) } else { (0, content.as_bytes().to_vec()) };

        let start = out.len() as u32;
        // The sizes come after the data, so they are 0 here, as from programs that write a stream.
        out.extend(b"PK\x03\x04\x14\0\x08\0");
        out.extend(method.to_le_bytes());
        out.extend([0; 16]);
        out.extend((name.len() as u16).to_le_bytes());
        out.extend([0; 2]);
        out.extend(name.as_bytes());
        out.extend(&data);

        directory.extend(b"PK\x01\x02\x14\0\x14\0\x08\0");
        directory.extend(method.to_le_bytes());
        directory.extend([0; 4]);
        directory.extend(crc.sum().to_le_bytes());
        directory.extend((data.len() as u32).to_le_bytes());
        directory.extend((content.len() as u32).to_le_bytes());
        directory.extend((name.len() as u16).to_le_bytes());
        directory.extend([0; 12]);
        directory.extend(start.to_le_bytes());
        directory.extend(name.as_bytes());
    }

    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([(files.len() as u16).to_le_bytes(); 2].as_flattened());
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);

    out
}

/// A box from the origin. `extra` is for each of its triangles.
fn cuboid([x, y, z]: [f32; 3], is_inside_out: bool, extra: &str) -> String {
    let corner = |index: usize| [index & 1, index >> 1 & 1, index >> 2].map(|far| far as f32);

    let vertices: String = (0..8)
        .map(corner)
        .map(|[a, b, c]| format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", a * x, b * y, c * z))
        .collect();

    let sides = [[0, 2, 1, 3], [4, 5, 6, 7], [0, 1, 4, 5], [2, 6, 3, 7], [0, 4, 2, 6], [1, 3, 5, 7]];

    let triangles: String = sides
        .iter()
        .flat_map(|&[a, b, c, d]| [[a, b, c], [b, d, c]])
        .map(|[a, b, c]| if is_inside_out { [a, c, b] } else { [a, b, c] })
        .map(|[a, b, c]| format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\" {extra}/>"))
        .collect();

    format!("<mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh>")
}

fn model(attributes: &str, resources: &str, build: &str) -> String {
    format!("<model {attributes}><resources>{resources}</resources><build>{build}</build></model>")
}

fn read(model: &str) -> Result<Project, String> {
    let bytes = zip(&[("_rels/.rels", RELS), ("3D/3dmodel.model", model)], true);

    Project::read(&bytes).map_err(|error| error.to_string())
}

/// The lowest and the highest corner of a part of a copy.
fn corners(part: &Part, copy: &Transform) -> [[f64; 3]; 2] {
    let place = combined(copy, &part.transform).0;
    let mut corners = [[f64::MAX; 3], [f64::MIN; 3]];

    for &[x, y, z] in &part.mesh.vertices {
        for (axis, [a, b, c, d]) in place.into_iter().enumerate() {
            let at = a * f64::from(x) + b * f64::from(y) + c * f64::from(z) + d;
            corners[0][axis] = corners[0][axis].min(at);
            corners[1][axis] = corners[1][axis].max(at);
        }
    }

    corners.map(|corner| corner.map(|value| (value * 1000.0).round() / 1000.0 + 0.0))
}

fn whole(project: &Project, object: usize, copy: usize) -> Vec<[[f64; 3]; 2]> {
    let object = &project.objects[object];

    object.parts.iter().map(|part| corners(part, &object.copies[copy].transform)).collect()
}

#[test]
fn units_become_millimetres() {
    let object = format!("<object id=\"1\">{}</object>", cuboid([1.0, 2.0, 3.0], false, ""));
    let item = "<item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 10 0 0\"/>";

    for (unit, size) in [
        ("unit=\"millimeter\"", 1.0),
        ("unit=\"inch\"", 25.4),
        ("unit=\"centimeter\"", 10.0),
        ("unit=\"meter\"", 1000.0),
    ] {
        let project = read(&model(unit, &object, item)).unwrap();

        let [[low, high]] = whole(&project, 0, 0)[..] else { panic!("one part") };
        let expected = [[10.0, 0.0, 0.0], [11.0, 2.0, 3.0]].as_flattened().iter().map(|value| value * size);

        assert!([low, high].as_flattened().iter().zip(expected).all(|(at, other)| (at - other).abs() < 1e-3), "{unit}");
        assert!(!project.is_project && project.settings.is_none() && project.plates.is_empty());
    }
}

#[test]
fn components_are_parts_where_they_are_put() {
    let resources = format!(
        "<object id=\"1\">{}</object>\
         <object id=\"2\"><components><component objectid=\"1\"/>\
         <component objectid=\"1\" transform=\"0 1 0 -1 0 0 0 0 1 10 0 0\"/></components></object>\
         <object id=\"3\" name=\"Both\"><components><component objectid=\"2\" transform=\"2 0 0 0 2 0 0 0 2 0 0 5\"/>\
         </components></object>",
        cuboid([1.0, 2.0, 3.0], false, "")
    );

    let build = "<item objectid=\"3\"/><item objectid=\"3\" transform=\"1 0 0 0 1 0 0 0 1 100 0 0\" printable=\"0\"/>";
    let project = read(&model("", &resources, build)).unwrap();

    assert_eq!((project.objects.len(), &project.objects[0].name[..]), (1, "Both"));
    assert_eq!(project.objects[0].copies.iter().map(|copy| copy.is_printed).collect::<Vec<_>>(), [true, false]);
    assert_eq!(whole(&project, 0, 0), [[[0.0, 0.0, 5.0], [2.0, 4.0, 11.0]], [[16.0, 0.0, 5.0], [20.0, 2.0, 11.0]]]);
    assert_eq!(whole(&project, 0, 1)[0], [[100.0, 0.0, 5.0], [102.0, 4.0, 11.0]]);
}

/// OrcaSlicer takes the first one for both, as `docs/orcaslicer-bugs.md` says.
#[test]
fn objects_of_two_files_may_have_the_same_number() {
    let object = |size: f32| model("", &format!("<object id=\"1\">{}</object>", cuboid([size; 3], false, "")), "");

    let resources = "<object id=\"5\"><components><component p:path=\"/3D/a.model\" objectid=\"1\"/></components></object>\
                     <object id=\"6\"><components><component p:path=\"/3D/b.model\" objectid=\"1\"/></components></object>";

    let root = model("", resources, "<item objectid=\"5\"/><item objectid=\"6\"/>");

    let more = RELS.replace("3dmodel.model", "a.model").replace(
        "</Relationships>",
        "<Relationship Target=\"/3D/b.model\" Id=\"b\" \
         Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/></Relationships>",
    );

    let files = [
        ("_rels/.rels", RELS),
        ("3D/_rels/3dmodel.model.rels", &more),
        ("3D/3dmodel.model", &root),
        ("3D/a.model", &object(10.0)),
        ("3D/b.model", &object(20.0)),
    ];

    for is_packed in [true, false] {
        let project = Project::read(&zip(&files, is_packed)).unwrap();

        assert_eq!(whole(&project, 0, 0), [[[0.0; 3], [10.0; 3]]]);
        assert_eq!(whole(&project, 1, 0), [[[0.0; 3], [20.0; 3]]]);
    }
}

#[test]
fn a_mesh_that_is_inside_out_is_turned() {
    let meshes = [false, true].map(|is_inside_out| {
        let object = format!("<object id=\"1\">{}</object>", cuboid([1.0; 3], is_inside_out, ""));

        read(&model("", &object, "<item objectid=\"1\"/>")).unwrap().objects.remove(0).parts.remove(0).mesh
    });

    assert_eq!(meshes[0], meshes[1]);
}

#[test]
fn only_projects_keep_heights_and_not_all() {
    let risen = |up: f32, attributes: &str, item: &str, parts: usize| {
        let mesh = cuboid([10.0; 3], false, "");
        let components: String = (0..parts).map(|_| "<component objectid=\"1\"/>").collect();
        let resources =
            format!("<object id=\"1\">{mesh}</object><object id=\"2\"><components>{components}</components></object>");
        let build = format!("<item objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 0 0 {up}\" {item}/>");
        let application = "<metadata name=\"Application\">OrcaSlicer-2.5.5</metadata>";
        let text = model("", &resources, &build).replace("<resources>", &format!("{attributes}<resources>"));
        let project = read(&text).unwrap();

        assert_eq!(project.is_project, attributes == application);

        (project.rise(&project.objects[0], &project.objects[0].copies[0]) * 100.0).round() / 100.0
    };

    let orca = "<metadata name=\"Application\">OrcaSlicer-2.5.5</metadata>";

    // Another program's.
    assert_eq!([risen(5.0, "", "", 1), risen(-5.0, "", "", 2)], [-5.0, 5.0]);
    // One part, which is above the bed, sunk, or below it.
    assert_eq!([5.0, -4.0, -11.0].map(|up| risen(up, orca, "", 1)), [-5.0, 0.0, 11.0]);
    // The same with several.
    assert_eq!([5.0, -4.0, -11.0].map(|up| risen(up, orca, "", 2)), [0.0, 0.0, 1.05]);
    assert_eq!([5.0, -11.0].map(|up| risen(up, orca, "auto_drop=\"0\"", 1)), [0.0, 0.0]);
}

/// A cube for each place, in a file with so many plates. The settings are those of the second one.
fn with_plates(count: usize, places: &[[f32; 3]], settings: &[(&str, &str)]) -> Project {
    let cube = cuboid([10.0; 3], false, "");
    let item = |[x, y, z]: &[f32; 3]| format!("<item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 {x} {y} {z}\"/>");
    let items: String = places.iter().map(item).collect();
    let application = "<metadata name=\"Application\">OrcaSlicer-2.5.5</metadata><resources>";

    let text = model("", &format!("<object id=\"1\">{cube}</object>"), &items).replace("<resources>", application);

    let plate = |number: usize| {
        let data = |(key, value): &(&str, &str)| format!("<metadata key=\"{key}\" value=\"{value}\"/>");
        let own: String = settings.iter().filter(|_| number == 2).map(data).collect();
        let name = format!("No. {number}");

        format!("<plate>{}{}{own}</plate>", data(&("plater_id", &number.to_string())), data(&("plater_name", &name)))
    };

    let plates: String = (1..=count).map(plate).collect();
    let config = format!("<?xml version=\"1.0\"?><config>{plates}</config>");

    let files =
        [("_rels/.rels", RELS), ("3D/3dmodel.model", &text[..]), ("Metadata/model_settings.config", &config[..])];

    Project::read(&zip(&files, true)).unwrap()
}

#[test]
fn copies_are_on_the_plate_where_they_stand() {
    let bed = Bed { low: [0.0; 2], high: [200.9, 100.0], height: 150.0 };

    // Three plates are in two columns, and two are 240 mm apart, as OrcaSlicer takes the bed as 200 mm wide.
    let places = [
        [50.0, 50.0, 0.0],
        [290.0, 50.0, 0.0],
        [50.0, -70.0, 0.0],
        // Between two, and where a fourth would be.
        [220.0, 50.0, 0.0],
        [290.0, -70.0, 0.0],
        // Over an edge.
        [199.0, 50.0, 0.0],
    ];

    let project = with_plates(3, &places, &[]);
    let copies = |plate: usize| project.on_plates(&bed)[plate].iter().map(|copy| copy.1).collect::<Vec<_>>();

    assert_eq!(project.plate_shift(1, &bed), [240.0, 0.0]);
    assert_eq!(project.plate_shift(2, &bed), [0.0, -120.0]);
    assert_eq!([0, 1, 2].map(copies), [vec![0, 5], vec![1], vec![2]]);

    // A file without plates has one.
    let alone = with_plates(0, &places, &[]);

    assert_eq!(alone.on_plates(&bed), [vec![(0, 0), (0, 5)]]);
    assert_eq!(alone.listed_on_plates()[0].len(), places.len());
}

#[test]
fn reads_the_settings_of_a_plate() {
    let own = |settings: &[(&str, &str)]| {
        let plates = with_plates(2, &[[0.0; 3]], settings).plates;

        assert_eq!((&plates[0].settings[..], &plates[1].name[..]), (&[][..], "No. 2"));

        plates[1].settings.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join(", ")
    };

    let usual = [
        ("locked", "false"),
        ("bed_type", "SuperTack Plate"),
        ("print_sequence", "by object"),
        ("spiral_mode", "true"),
        ("skirt_start_angle", "-90.5"),
    ];

    assert_eq!(
        own(&usual),
        "curr_bed_type=Supertack Plate, print_sequence=by object, spiral_mode=1, skirt_start_angle=-90.5"
    );

    let strange =
        [("bed_type", "Ice"), ("print_sequence", "at once"), ("spiral_mode", "1"), ("skirt_start_angle", "200")];

    assert_eq!(own(&strange), "curr_bed_type=Cool Plate, print_sequence=by layer, spiral_mode=0");
    assert_eq!(own(&[("skirt_start_angle", "left")]), "");
}

#[test]
fn broken_paint_is_left_out() {
    let painted = |name: &str, text: &str| {
        let mesh = cuboid([1.0; 3], false, &format!("{name}=\"{text}\""));
        let project = read(&model("", &format!("<object id=\"1\">{mesh}</object>"), "<item objectid=\"1\"/>")).unwrap();
        let part = &project.objects[0].parts[0];

        [part.supports.clone(), part.seams.clone()]
    };

    for (name, own) in [("paint_supports", 0), ("paint_seam", 1)] {
        let is_painted = |text: &str, color: Color| {
            let paint = painted(name, text);

            paint[own].has(color) && paint[1 - own].is_empty()
        };

        assert!(is_painted("4", Color::WANTED) && is_painted("8", Color::BLOCKED));
        assert!(["", "0", "FFFF3", "what"].into_iter().all(|text| painted(name, text)[own].is_empty()));
    }
}

#[test]
fn reads_what_orcaslicer_wrote() {
    let project = Project::read(WRITTEN).unwrap();
    let kinds = |object: usize| project.objects[object].parts.iter().map(|part| part.kind).collect::<Vec<_>>();

    assert!(project.is_project && project.settings.is_some());
    assert_eq!(project.plates.len(), 1);
    assert_eq!(project.plates[0].name, "First & <best>");
    assert_eq!(project.objects.iter().map(|object| object.copies.len()).sum::<usize>(), 2);
    assert!(project.objects.iter().all(|object| object.name.ends_with("\" & more")));
    assert!((0..project.objects.len()).all(|object| kinds(object)[0] == PartKind::Model));
}

#[test]
fn says_what_is_wrong() {
    let object = format!("<object id=\"1\">{}</object>", cuboid([1.0; 3], false, ""));
    let around = "<object id=\"1\"><components><component objectid=\"2\"/></components></object>\
                  <object id=\"2\"><components><component objectid=\"1\"/><component objectid=\"1\"/></components></object>";

    for broken in [
        model("", &object, "<item objectid=\"7\"/>"),
        model("", around, "<item objectid=\"1\"/>"),
        model("", &object.replace("v1=\"0\"", "v1=\"99\""), "<item objectid=\"1\"/>"),
        model("", &object.replace("v1=\"0\"", "v1=\"-1\""), "<item objectid=\"1\"/>"),
        model("", &format!("{object}{object}"), "<item objectid=\"1\"/>"),
        model("", &object, ""),
        "<model><resources>".into(),
        String::new(),
    ] {
        assert!(read(&broken).is_err(), "{broken:.200}");
    }

    assert!(Project::read(b"").is_err() && Project::read(b"solid cube").is_err());
    assert!(Project::read(&zip(&[("_rels/.rels", RELS)], true)).is_err());
}

/// Each object is twice the one before. All of it would fill any memory.
#[test]
fn a_small_file_cannot_become_enormous() {
    let mut resources = format!("<object id=\"1\">{}</object>", cuboid([1.0; 3], false, ""));

    for id in 2..60 {
        let half = format!("<component objectid=\"{}\"/>", id - 1);
        resources += &format!("<object id=\"{id}\"><components>{half}{half}</components></object>");
    }

    assert!(read(&model("", &resources, "<item objectid=\"59\"/>")).is_err());

    // What is packed a thousand times smaller is no model.
    assert!(read(&model("", &" ".repeat(50_000_000), "")).is_err());
}

#[test]
fn damaged_files_are_no_crash() {
    for length in (0..WRITTEN.len()).step_by(97) {
        assert!(Project::read(&WRITTEN[..length]).is_err());
    }

    let mut number = 1_u32;

    for _ in 0..300 {
        let mut bytes = WRITTEN.to_vec();

        for _ in 0..3 {
            number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = number as usize % bytes.len();
            bytes[at] ^= (number >> 24) as u8;
        }

        // Some are in parts of the file that nothing is read from.
        let _ = Project::read(&bytes);
    }
}
