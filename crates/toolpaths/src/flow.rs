// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Flow.cpp and Flow.hpp.

use std::f64::consts::PI;

use crabslicer_geometry::Scale;

use crate::ToolpathError;

/// How much further apart than their width the threads of a bridge are laid.
const BRIDGE_GAP: f32 = 0.05;

/// The cross-section of a printed line, in millimetres: a rectangle with rounded sides, or a round thread in the air.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    width: f32,
    height: f32,
    spacing: f32,
    is_bridge: bool,
}

/// How lines are printed where nothing is under them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeLines {
    /// In millimetres. `None` is as wide as other lines, and for round threads as the nozzle.
    pub width: Option<f64>,

    /// How much they take, compared with what they should.
    pub ratio: f64,
}

impl BridgeLines {
    /// As wide as the nozzle, since nothing below presses a line wider.
    pub fn usual(nozzle_diameter: f32) -> Self {
        Self { width: Some(nozzle_diameter.into()), ratio: 1.0 }
    }

    /// A line in place of `usual`: a round thread, or one as high as the layer.
    pub fn flow(&self, nozzle_diameter: f32, usual: Flow, is_thread: bool) -> Result<Flow, ToolpathError> {
        let width = self.width.map(|width| width as f32);

        if is_thread {
            return Flow::bridge(width.unwrap_or(nozzle_diameter) * self.ratio.sqrt() as f32);
        }

        width.map_or(Ok(usual), |width| Flow::new(width, usual.height))?.with_ratio(self.ratio)
    }
}

impl Flow {
    /// A line pressed onto the layer below, as high as the layer.
    pub fn new(width: f32, height: f32) -> Result<Self, ToolpathError> {
        let is_usable = width.is_finite() && height > 0.0;
        let spacing = width - height * (1.0 - 0.25 * PI) as f32;

        if !is_usable || spacing <= 0.0 {
            return Err(ToolpathError::LineTooNarrow);
        }

        Ok(Self { width, height, spacing, is_bridge: false })
    }

    /// A round thread in the air.
    pub fn bridge(diameter: f32) -> Result<Self, ToolpathError> {
        if !diameter.is_finite() || diameter <= 0.0 {
            return Err(ToolpathError::LineTooNarrow);
        }

        Ok(Self { width: diameter, height: diameter, spacing: diameter + BRIDGE_GAP, is_bridge: true })
    }

    /// A line that is wider or narrower, so that it fills that much of the layer.
    pub fn with_spacing(self, spacing: f32) -> Result<Self, ToolpathError> {
        let mut flow = Self { spacing, ..self };

        if self.is_bridge {
            flow.width = spacing - (self.spacing - self.width);
            flow.height = flow.width;
        } else {
            flow.width += spacing - self.spacing;
        }

        let is_usable = if self.is_bridge { flow.width > 0.0 } else { flow.width >= flow.height };

        if is_usable && spacing.is_finite() { Ok(flow) } else { Err(ToolpathError::LineTooNarrow) }
    }

    /// One as wide, pressed onto a layer that is further away or nearer.
    pub fn with_height(self, height: f32) -> Result<Self, ToolpathError> {
        Self::new(self.width, height)
    }

    /// One that takes `ratio` times as much, but lies as far from the next line as before.
    pub fn with_ratio(self, ratio: f64) -> Result<Self, ToolpathError> {
        /// In mm². Less of a change is none.
        const LEAST: f64 = 1e-4;

        let area = self.area() as f32;
        let wanted = (self.area() * ratio) as f32;
        let rounding = 1.0 - 0.25 * PI;

        if f64::from(wanted) > f64::from(area) + LEAST {
            // With no gap left to fill it grows higher. That it has a gap does not happen.
            if wanted / self.height > self.spacing {
                let height = wanted / self.spacing;
                let width = (f64::from(self.spacing) + f64::from(height) * rounding) as f32;

                return Ok(Self { width, height, ..self });
            }

            return Self::new((f64::from(area / self.height) + f64::from(self.height) * rounding) as f32, self.height);
        }

        if f64::from(wanted) < f64::from(area) - LEAST {
            let width = self.width - (area - wanted) / self.height;

            if width > self.height {
                return Self::new(width, self.height);
            }

            // So little that it becomes a round thread.
            let diameter = (2.0 * (f64::from(wanted) / PI).sqrt()) as f32;

            if diameter.is_nan() || diameter <= 0.0 {
                return Err(ToolpathError::LineTooNarrow);
            }

            return Ok(Self { width: diameter, height: diameter, ..self });
        }

        Ok(self)
    }

    /// The width of a wall or of infill, for a nozzle, where none is set.
    pub fn usual_width(nozzle_diameter: f32) -> f32 {
        1.125 * nozzle_diameter
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// How far apart the middles of two lines are. Less than the width: the rounded sides overlap.
    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    pub fn is_bridge(&self) -> bool {
        self.is_bridge
    }

    /// The area of the cross-section in mm², which is how many mm³ a millimetre of line takes.
    pub fn area(&self) -> f64 {
        let (width, height) = (f64::from(self.width), f64::from(self.height));

        let area = if self.is_bridge {
            f64::from(self.width * self.width) * 0.25 * PI
        } else {
            height * (width - height * (1.0 - 0.25 * PI))
        };

        f64::from(area as f32)
    }

    /// Cut off to whole units, not rounded.
    pub fn scaled_width(&self, scale: Scale) -> i64 {
        scale.scaled(self.width.into()) as i64
    }

    pub fn scaled_spacing(&self, scale: Scale) -> i64 {
        scale.scaled(self.spacing.into()) as i64
    }
}
