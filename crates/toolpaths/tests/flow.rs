// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: tests/fff_print/test_flow.cpp.

use std::f32::consts::PI;

use crabslicer_toolpaths::{Flow, ToolpathError};

fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-5, "{actual}, not {expected}");
}

#[test]
fn lines_overlap_by_their_rounded_sides() {
    let (nozzle_diameter, height) = (0.4, 0.4);

    for width in [Flow::usual_width(nozzle_diameter), 1.0] {
        assert_close(Flow::new(width, height).unwrap().spacing(), width - height * (1.0 - PI / 4.0));
    }
}

#[test]
fn the_usual_width_does_not_depend_on_the_height() {
    for height in [0.15, 0.25] {
        assert_close(Flow::new(Flow::usual_width(0.25), height).unwrap().width(), 1.125 * 0.25);
    }
}

#[test]
fn bridges_are_as_wide_as_their_thread() {
    let flow = Flow::bridge(0.4).unwrap();

    assert_close(flow.width(), 0.4);
    assert_close(flow.height(), 0.4);
    assert_close(flow.spacing(), 0.45);
    assert_close(flow.area() as f32, PI * 0.04);
}

#[test]
fn a_ratio_is_of_what_a_line_takes() {
    // A line as wide as it is high cannot get narrower, so less of it is a round thread. A wider one gets narrower, and
    // more makes any line wider.
    for (width, ratio) in [(0.2, 0.95), (0.2, 0.5), (0.3, 0.95), (0.2, 1.2)] {
        let flow = Flow::new(width, 0.2).unwrap();
        let share = flow.with_ratio(ratio).unwrap().area() / flow.area();

        assert!((share / ratio - 1.0).abs() < 1e-4, "{width} {ratio}: {share}");
    }
}

// Not from OrcaSlicer.
#[test]
fn a_line_must_be_wider_than_its_rounded_sides() {
    for (width, height) in [(0.05, 0.4), (0.0, 0.2), (0.4, 0.0), (0.4, -1.0), (f32::NAN, 0.2), (0.4, f32::NAN)] {
        assert_eq!(Flow::new(width, height), Err(ToolpathError::LineTooNarrow), "{width} {height}");
    }

    assert_eq!(Flow::bridge(0.0), Err(ToolpathError::LineTooNarrow));
    assert_eq!(Flow::bridge(f32::INFINITY), Err(ToolpathError::LineTooNarrow));
}
