// SPDX-License-Identifier: AGPL-3.0-only

//! Turns toolpaths into G-code, the commands that a printer follows.
//!
//! [`make_gcode`] prints one object after the other in each layer. It puts the lines of [`crabslicer_toolpaths`] in
//! order, opens the walls where their seams go, and adds travel, retraction, speeds, temperatures and cooling. What a
//! printer needs before and after, such as finding its corner, is up to the caller: see [`CustomGcode`].

mod brim;
mod contours;
mod cooling;
mod export;
mod format;
mod layers;
mod lines;
mod outline_tree;
mod overhangs;
mod params;
mod random;
mod seam_paint;
mod seam_shapes;
mod seams;
mod skirt;
mod spline;
mod supports;
mod surface;
#[cfg(test)]
mod tests;
mod thinning;
mod vectors;
mod writer;

use std::fmt;

use crabslicer_clipper::ClipError;
use crabslicer_toolpaths::ToolpathError;

pub use export::{
    CustomGcode, FirstLayer, Gcode, Object, OwnSettings, PrintedRegion, Solid, make_gcode, measure_first_layer,
    starts_with_lines,
};
pub use format::general;
pub use layers::{Own, PrintedLayer, plan_layers, starts_on_bed};
pub use params::{
    Accelerations, AutoBrim, Brim, BrimEars, BrimKind, Cooling, Ear, Filament, Flavor, FlowRatios, GcodeParams, Jerks,
    LiftKind, MachineLimits, OtherFlowRatios, Retraction, SeamPosition, Skirt, SpeedShare, Speeds, Temperatures,
};
pub use seam_paint::SeamPaint;
pub use seam_shapes::{SeamKind, SeamShape};
pub use seams::SeamRequests;
pub use surface::{ModelSurface, SurfacePart};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GcodeError {
    /// `is_cancelled` said so.
    Cancelled,

    /// The regions, walls and infill are not of the same layers.
    LayersDiffer,

    /// A setting is too small or too large.
    OutOfRange,

    /// Seams should be where nobody sees them, but nobody said what the model looks like.
    NoSurface,

    /// The settings of the lines are not usable, or the skirt or the brim could not be made.
    Toolpaths(ToolpathError),
}

impl fmt::Display for GcodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::LayersDiffer => write!(f, "the regions, walls and infill are not of the same layers"),
            Self::OutOfRange => write!(f, "a setting is too small or too large"),
            Self::NoSurface => write!(f, "the surface of the model is needed to hide the seams"),
            Self::Toolpaths(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for GcodeError {}

impl From<ToolpathError> for GcodeError {
    fn from(error: ToolpathError) -> Self {
        if error == ToolpathError::Cancelled { Self::Cancelled } else { Self::Toolpaths(error) }
    }
}

impl From<ClipError> for GcodeError {
    fn from(error: ClipError) -> Self {
        ToolpathError::from(error).into()
    }
}

#[cfg(feature = "parallel")]
fn for_each_layer<U: Send>(
    count: usize,
    make: impl Fn(usize) -> Result<U, GcodeError> + Sync + Send,
) -> Result<Vec<U>, GcodeError> {
    use rayon::prelude::*;

    (0..count).into_par_iter().map(make).collect()
}

#[cfg(not(feature = "parallel"))]
fn for_each_layer<U>(count: usize, make: impl Fn(usize) -> Result<U, GcodeError>) -> Result<Vec<U>, GcodeError> {
    (0..count).map(make).collect()
}
