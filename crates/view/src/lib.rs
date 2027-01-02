// SPDX-License-Identifier: AGPL-3.0-only

//! The 3D view: the bed, models, and the lines of a print. It draws to a texture and knows of no window or interface,
//! so that any program with wgpu can show it.

mod camera;
mod lines;
mod print;

use std::collections::HashMap;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use wgpu::util::DeviceExt;

pub use camera::Camera;
pub use glam;
pub use lines::{LineKind, Lines, Stroke};
pub use print::{Mark, Moment, Print};
pub use wgpu;

/// What [`View::texture`] is made of. The colors in it are ready for the screen (sRGB), though it does not say so.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
const SAMPLES: u32 = 4;

/// How many colors there are in a [`Palette`], and the first of some of them. The shader has the same numbers.
const COLORS: usize = 28;
const TRAVEL_COLOR: u32 = 18;
const WIPE_COLOR: u32 = 19;
const NOZZLE_COLOR: u32 = 20;
const MARK_COLOR: u32 = 25;

/// Buffers are split so that none is larger than this. A browser may allow no more than 256 MiB.
const LARGEST_BUFFER: usize = 128 << 20;

/// The corners of a line's eight triangles; the shader knows where they are.
const LINE_INDICES: [u16; 24] = [0, 4, 5, 0, 5, 1, 1, 5, 6, 1, 6, 2, 3, 0, 1, 3, 1, 2, 7, 6, 5, 7, 5, 4];

/// Red, green and blue as on the screen (sRGB), from 0 to 1.
pub type Color = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Of the background, at the top and at the bottom.
    pub backdrop: [Color; 2],
    pub bed: Color,

    /// Of the bed's grid: every centimetre, every fifth of those, and the edge.
    pub grid: [Color; 3],

    /// What pale lines go towards. Each model has a color of its own in [`Standing`].
    pub model: Color,

    /// For each [`LineKind`].
    pub lines: [Color; LineKind::ALL.len()],

    /// Of slow, middling and fast lines.
    pub scale: [Color; 3],
    pub travel: Color,

    /// Of moving back over a line with the filament pulled back.
    pub wipe: Color,

    /// For each [`Mark`].
    pub marks: [Color; Mark::ALL.len()],

    /// Its tip, and the block above.
    pub nozzle: [Color; 2],
}

/// What is on the bed.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "there is one for each picture, and no list of them")]
pub enum Shown {
    Models,
    Lines {
        /// How many layers, from the lowest up.
        layers: usize,

        /// The rest of the models is a shadow above this height.
        shadow_above: Option<f32>,
    },

    /// What [`View::set_print`] got, up to a moment.
    Print {
        moment: Moment,
        shadow_above: Option<f32>,
    },
}

/// A model on the bed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standing {
    /// What it was called in [`View::set_shape`].
    pub shape: u64,

    /// How far it is moved from where its corners are.
    pub at: Vec2,
    pub color: Color,

    /// From 0 to 1. What is less than 1 is drawn last, and hides nothing.
    pub opacity: f32,
}

/// All that a picture depends on, besides the shapes and the lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// Width and height in pixels.
    pub size: [u32; 2],
    pub camera: Camera,

    /// Where the camera's target is drawn, from the middle: 1 is the right or upper edge.
    pub shift: Vec2,
    pub palette: Palette,
    pub shown: Shown,

    /// The lines do not go with them.
    pub models: Vec<Standing>,
}

impl Picture {
    /// Where a place in the world is in the picture: from -1 at the left and lower edge to 1. None behind the camera.
    pub fn find(&self, place: Vec3) -> Option<Vec2> {
        let clip = self.clip_matrix() * place.extend(1.0);
        (clip.w > 0.0).then(|| clip.truncate().truncate() / clip.w)
    }

    /// The camera's place, and the direction to what is here in the picture.
    pub fn ray(&self, place: Vec2) -> (Vec3, Vec3) {
        let eye = self.camera.eye();
        (eye, (self.clip_matrix().inverse().project_point3(place.extend(0.5)) - eye).normalize())
    }

    fn clip_matrix(&self) -> Mat4 {
        self.camera.to_clip(self.size[0] as f32 / self.size[1].max(1) as f32, self.shift)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Scene {
    to_clip: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
    model: [f32; 4],
    nozzle: [f32; 4],
    print: [f32; 4],
    colors: [[f32; 4]; COLORS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Corner {
    position: [f32; 3],
    color: u32,
}

struct Target {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    result: wgpu::Texture,
}

struct Pipelines {
    backdrop: wgpu::RenderPipeline,
    bed: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
    models: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    dots: wgpu::RenderPipeline,
    nozzle: wgpu::RenderPipeline,
}

/// Many of the same, in as many buffers as it takes.
struct Parts(Vec<(wgpu::Buffer, usize)>);

impl Parts {
    fn new<T: Pod>(device: &wgpu::Device, label: &str, all: &[T]) -> Self {
        let most = LARGEST_BUFFER.min(device.limits().max_buffer_size as usize) / size_of::<T>();
        let parts = all.chunks(most);

        Self(parts.map(|part| (buffer(device, label, part, wgpu::BufferUsages::VERTEX), part.len())).collect())
    }

    /// Calls `draw` with how many there are, for each buffer that has some of the range.
    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        range: Range<usize>,
        draw: impl Fn(&mut wgpu::RenderPass<'_>, u32),
    ) {
        let mut first = 0;

        for (buffer, count) in &self.0 {
            let (from, to) = (range.start.max(first), range.end.min(first + count));

            if from < to {
                let size = buffer.size() / *count as u64;
                pass.set_vertex_buffer(0, buffer.slice((from - first) as u64 * size..));
                draw(pass, (to - from) as u32);
            }

            first += count;
        }
    }
}

/// What a [`Print`] is drawn from.
struct PrintParts {
    lines: Parts,
    travels: Parts,
    wipes: Parts,
    marks: [Parts; Mark::ALL.len()],
}

pub struct View {
    pipelines: Pipelines,
    scene: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    line_indices: wgpu::Buffer,
    bed: wgpu::Buffer,
    grid: wgpu::Buffer,

    /// The corners and triangles of each.
    shapes: HashMap<u64, (wgpu::Buffer, wgpu::Buffer)>,
    lines: Parts,
    layer_ends: Vec<u32>,
    print: Option<PrintParts>,

    /// The line and the travel that the nozzle is on.
    unfinished: [wgpu::Buffer; 2],
    nozzle: wgpu::Buffer,
    target: Option<Target>,

    /// What is in the texture now.
    drawn: Option<Picture>,
}

impl View {
    /// `bed` is its width and depth in millimetres, around the origin.
    pub fn new(device: &wgpu::Device, bed: [f32; 2]) -> Self {
        let scene = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene"),
            size: size_of::<Scene>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: scene.as_entire_binding() }],
        });

        let (bed, grid) = bed_buffers(device, bed);

        let unfinished = [size_of::<lines::Line>(), size_of::<[Corner; 2]>()].map(|size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unfinished"),
                size: size as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });

        Self {
            pipelines: Pipelines::new(device, &layout),
            scene,
            bindings,
            line_indices: buffer(device, "line indices", &LINE_INDICES, wgpu::BufferUsages::INDEX),
            bed,
            grid,
            shapes: HashMap::new(),
            lines: Parts(Vec::new()),
            layer_ends: Vec::new(),
            print: None,
            unfinished,
            nozzle: buffer(device, "nozzle", &print::nozzle(), wgpu::BufferUsages::VERTEX),
            target: None,
            drawn: None,
        }
    }

    /// `size` is its width and depth in millimetres, around the origin.
    pub fn set_bed(&mut self, device: &wgpu::Device, size: [f32; 2]) {
        (self.bed, self.grid) = bed_buffers(device, size);
        self.drawn = None;
    }

    /// Keeps a shape to draw, by any number that stands for it from now on. Its triangles are given by the numbers of
    /// their corners, which are in millimetres.
    pub fn set_shape(&mut self, device: &wgpu::Device, shape: u64, corners: &[[f32; 3]], triangles: &[[u32; 3]]) {
        // A buffer may not be empty.
        if !triangles.is_empty() {
            let corners = buffer(device, "corners", corners, wgpu::BufferUsages::VERTEX);
            let triangles = buffer(device, "triangles", triangles, wgpu::BufferUsages::INDEX);
            self.shapes.insert(shape, (corners, triangles));
            self.drawn = None;
        }
    }

    pub fn has_shape(&self, shape: u64) -> bool {
        self.shapes.contains_key(&shape)
    }

    /// Forgets the others.
    pub fn keep_shapes(&mut self, is_kept: impl Fn(u64) -> bool) {
        self.shapes.retain(|shape, _| is_kept(*shape));
    }

    pub fn set_lines(&mut self, device: &wgpu::Device, lines: Lines) {
        // Those of before first, so that there is never room needed for both.
        self.lines.0.clear();
        self.lines = Parts::new(device, "lines", &lines.lines);
        self.layer_ends = lines.into_layer_ends();
        self.drawn = None;
    }

    /// What [`Shown::Print`] shows. None takes it away.
    pub fn set_print(&mut self, device: &wgpu::Device, print: Option<&Print>) {
        self.print = None;

        self.print = print.map(|print| PrintParts {
            lines: Parts::new(device, "printed", &print.lines.lines),
            travels: Parts::new(device, "travels", &print.travels),
            wipes: Parts::new(device, "wipes", &print.wipes),
            marks: print.marks.each_ref().map(|marks| Parts::new(device, "marks", marks)),
        });

        self.drawn = None;
    }

    /// What was drawn last. A picture of another size is in another texture.
    pub fn texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|target| &target.result)
    }

    /// Draws the picture, unless it is there already. Whether it did.
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, picture: &Picture) -> bool {
        if self.drawn.as_ref() == Some(picture) || picture.size.contains(&0) {
            return false;
        }

        let extent = wgpu::Extent3d { width: picture.size[0], height: picture.size[1], depth_or_array_layers: 1 };

        if self.texture().is_none_or(|texture| texture.size() != extent) {
            self.target = Some(Target::new(device, extent));
        }

        let Some(target) = &self.target else { return false };
        queue.write_buffer(&self.scene, 0, bytemuck::bytes_of(&scene(picture)));

        if let Shown::Print { moment, .. } = &picture.shown {
            let [line, travel] = &self.unfinished;

            if let Some(stroke) = moment.line {
                queue.write_buffer(line, 0, bytemuck::bytes_of(&lines::Line::from(stroke)));
            }

            if let Some(path) = print::unfinished(moment) {
                queue.write_buffer(travel, 0, bytemuck::bytes_of(&path));
            }
        }

        let result = target.result.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("view") });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("view"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color,
                depth_slice: None,
                resolve_target: Some(&result),
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            ..Default::default()
        });

        pass.set_bind_group(0, &self.bindings, &[]);
        pass.set_pipeline(&self.pipelines.backdrop);
        pass.draw(0..3, 0..1);

        for (pipeline, vertices) in [(&self.pipelines.bed, &self.bed), (&self.pipelines.grid, &self.grid)] {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..(vertices.size() / size_of::<Corner>() as u64) as u32, 0..1);
        }

        let model = match picture.shown {
            Shown::Models => Some(&self.pipelines.models),
            Shown::Lines { layers, shadow_above } => {
                self.prepare_lines(&mut pass);
                self.lines.draw(&mut pass, lines::lowest(&self.layer_ends, layers), draw_lines);

                shadow_above.map(|_| &self.pipelines.shadow)
            }
            Shown::Print { moment, shadow_above } => {
                self.draw_print(&mut pass, &moment);

                shadow_above.map(|_| &self.pipelines.shadow)
            }
        };

        if let Some(pipeline) = model.filter(|_| !picture.models.is_empty()) {
            let places: Vec<[f32; 6]> = picture
                .models
                .iter()
                .map(|Standing { at, color: [red, green, blue], opacity, .. }| {
                    [at.x, at.y, *red, *green, *blue, *opacity]
                })
                .collect();

            pass.set_vertex_buffer(1, buffer(device, "places", &places, wgpu::BufferUsages::VERTEX).slice(..));

            for (pipeline, is_opaque) in [(pipeline, true), (&self.pipelines.shadow, false)] {
                pass.set_pipeline(pipeline);

                for (index, model) in (0..).zip(&picture.models) {
                    if (model.opacity >= 1.0) == is_opaque
                        && let Some((corners, triangles)) = self.shapes.get(&model.shape)
                    {
                        pass.set_vertex_buffer(0, corners.slice(..));
                        pass.set_index_buffer(triangles.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..(triangles.size() / 4) as u32, 0, index..index + 1);
                    }
                }
            }
        }

        drop(pass);
        queue.submit([encoder.finish()]);
        self.drawn = Some(picture.clone());

        true
    }

    fn prepare_lines(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipelines.lines);
        pass.set_index_buffer(self.line_indices.slice(..), wgpu::IndexFormat::Uint16);
    }

    fn draw_print(&self, pass: &mut wgpu::RenderPass<'_>, moment: &Moment) {
        let Some(print) = &self.print else { return };
        let [line, travel] = &self.unfinished;
        let range = |[from, to]: [usize; 2]| from..to;

        self.prepare_lines(pass);
        print.lines.draw(pass, 0..moment.lines, draw_lines);

        if moment.line.is_some() {
            pass.set_vertex_buffer(0, line.slice(..));
            draw_lines(pass, 1);
        }

        if moment.nozzle.is_some() {
            pass.set_pipeline(&self.pipelines.nozzle);
            pass.set_vertex_buffer(0, self.nozzle.slice(..));
            pass.draw(0..(self.nozzle.size() / size_of::<Corner>() as u64) as u32, 0..1);
        }

        pass.set_pipeline(&self.pipelines.grid);
        print.travels.draw(pass, range(moment.travels), |pass, count| pass.draw(0..2 * count, 0..1));
        print.wipes.draw(pass, range(moment.wipes), |pass, count| pass.draw(0..2 * count, 0..1));

        if moment.travel.or(moment.wipe).is_some() {
            pass.set_vertex_buffer(0, travel.slice(..));
            pass.draw(0..2, 0..1);
        }

        pass.set_pipeline(&self.pipelines.dots);

        for (marks, shown) in print.marks.iter().zip(moment.marks) {
            marks.draw(pass, range(shown), |pass, count| pass.draw(0..6, 0..count));
        }
    }
}

fn draw_lines(pass: &mut wgpu::RenderPass<'_>, count: u32) {
    pass.draw_indexed(0..LINE_INDICES.len() as u32, 0, 0..count);
}

impl Target {
    fn new(device: &wgpu::Device, size: wgpu::Extent3d) -> Self {
        let texture = |label, format, sample_count, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            })
        };

        let view = |texture: wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
        let read = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;

        Self {
            color: view(texture("view samples", FORMAT, SAMPLES, wgpu::TextureUsages::empty())),
            depth: view(texture("view depth", DEPTH_FORMAT, SAMPLES, wgpu::TextureUsages::empty())),
            result: texture("view", FORMAT, 1, read),
        }
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, scene: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders.wgsl"));

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("view"),
            bind_group_layouts: &[Some(scene)],
            immediate_size: 0,
        });

        let make = |name: &str, topology, buffers: &[wgpu::VertexBufferLayout<'_>], writes_depth, blend| {
            let buffers: Vec<_> = buffers.iter().cloned().map(Some).collect();

            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(&format!("{name}_vertex")),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(writes_depth),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(&format!("{name}_fragment")),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let bed = [wgpu::VertexBufferLayout {
            array_stride: size_of::<Corner>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32],
        }];

        let model = [
            wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            },
            wgpu::VertexBufferLayout {
                array_stride: size_of::<[f32; 6]>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![1 => Float32x2, 2 => Float32x3, 3 => Float32],
            },
        ];

        let lines = [wgpu::VertexBufferLayout {
            array_stride: size_of::<lines::Line>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32, 2 => Uint32],
        }];

        let dots = [wgpu::VertexBufferLayout {
            array_stride: size_of::<Corner>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32],
        }];

        let triangles = wgpu::PrimitiveTopology::TriangleList;

        Self {
            backdrop: make("backdrop", triangles, &[], false, None),
            bed: make("bed", triangles, &bed, false, None),
            grid: make("bed", wgpu::PrimitiveTopology::LineList, &bed, false, None),
            models: make("model", triangles, &model, true, None),
            shadow: make("model", triangles, &model, false, Some(wgpu::BlendState::ALPHA_BLENDING)),
            lines: make("line", triangles, &lines, true, None),
            dots: make("dot", triangles, &dots, false, None),
            nozzle: make("nozzle", triangles, &bed, true, None),
        }
    }
}

fn buffer<T: Pod>(device: &wgpu::Device, label: &str, contents: &[T], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let contents = bytemuck::cast_slice(contents);
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
}

/// The surface, and the lines on it: one each centimetre from the middle.
fn bed_buffers(device: &wgpu::Device, size: [f32; 2]) -> (wgpu::Buffer, wgpu::Buffer) {
    let [x, y] = size.map(|length| length / 2.0);
    // Just below the first layer.
    let vertex = |x, y, color| Corner { position: [x, y, -0.02], color };
    let surface = [[-x, -y], [x, -y], [x, y], [-x, -y], [x, y], [-x, y]].map(|[x, y]| vertex(x, y, 2));

    let steps = |half: f32| {
        let count = (half / 10.0).ceil() as i32 - 1;

        (-count..=count).map(|step| (step as f32 * 10.0, if step % 5 == 0 { 4 } else { 3 }))
    };

    let mut grid = Vec::new();

    // The brighter lines last, on top.
    for wanted in [3, 4] {
        for (at, color) in steps(x).filter(|line| line.1 == wanted) {
            grid.extend([vertex(at, -y, color), vertex(at, y, color)]);
        }

        for (at, color) in steps(y).filter(|line| line.1 == wanted) {
            grid.extend([vertex(-x, at, color), vertex(x, at, color)]);
        }
    }

    let corners = [[-x, -y], [x, -y], [x, y], [-x, y]];

    for (index, from) in corners.into_iter().enumerate() {
        let to = corners[(index + 1) % 4];
        grid.extend([vertex(from[0], from[1], 5), vertex(to[0], to[1], 5)]);
    }

    let usage = wgpu::BufferUsages::VERTEX;

    (buffer(device, "bed", &surface, usage), buffer(device, "grid", &grid, usage))
}

fn scene(picture: &Picture) -> Scene {
    let Palette { backdrop, bed, grid, model, lines, scale, travel, wipe, marks, nozzle } = picture.palette;
    let all = backdrop.into_iter().chain([bed]).chain(grid).chain([model]).chain(lines);
    let mut colors = [[0.0; 4]; COLORS];

    let all = all.chain([travel, wipe]).chain(nozzle).chain(scale).chain(marks);

    for (slot, [red, green, blue]) in colors.iter_mut().zip(all) {
        *slot = [red, green, blue, 1.0];
    }

    let (moment, shadow) = match picture.shown {
        Shown::Models => (None, None),
        Shown::Lines { shadow_above, .. } => (None, shadow_above),
        Shown::Print { moment, shadow_above } => (Some(moment), shadow_above),
    };

    let (lowest, opacity) = shadow.map_or((f32::MIN, 1.0), |height| (height, 0.12));
    let moment = moment.unwrap_or_default();
    let [width, height] = picture.size.map(|size| moment.dot / size as f32);

    Scene {
        to_clip: picture.clip_matrix().to_cols_array_2d(),
        eye: picture.camera.eye().extend(1.0).to_array(),
        light: picture.camera.light().extend(0.0).to_array(),
        model: [lowest, opacity, 0.0, 0.0],
        nozzle: moment.nozzle.unwrap_or_default().extend(0.0).to_array(),
        print: [moment.pale_below.unwrap_or(f32::MIN), f32::from(moment.colors_value), width, height],
        colors,
    }
}
