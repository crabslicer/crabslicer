// SPDX-License-Identifier: AGPL-3.0-only

struct Scene {
    to_clip: mat4x4<f32>,
    eye: vec4<f32>,
    /// Where the light comes from.
    light: vec4<f32>,
    /// x: below this height the model is not drawn. y: how opaque the model is.
    model: vec4<f32>,
    colors: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> scene: Scene;

fn lit(color: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    return color * (0.34 + 0.68 * max(dot(normal, scene.light.xyz), 0.0));
}

// The background, from the top of the picture to the bottom.

struct Backdrop {
    @builtin(position) position: vec4<f32>,
    @location(0) depth: f32,
}

@vertex
fn backdrop_vertex(@builtin(vertex_index) index: u32) -> Backdrop {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Backdrop(vec4<f32>(corner * 2.0 - 1.0, 1.0, 1.0), 1.0 - corner.y);
}

@fragment
fn backdrop_fragment(in: Backdrop) -> @location(0) vec4<f32> {
    return mix(scene.colors[0], scene.colors[1], in.depth);
}

// The bed and its grid.

struct Flat {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn bed_vertex(@location(0) position: vec3<f32>, @location(1) color: u32) -> Flat {
    return Flat(scene.to_clip * vec4<f32>(position, 1.0), scene.colors[color]);
}

@fragment
fn bed_fragment(in: Flat) -> @location(0) vec4<f32> {
    return in.color;
}

// The models, with flat faces.

struct Model {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) @interpolate(flat) color: vec3<f32>,
}

@vertex
fn model_vertex(
    @location(0) position: vec3<f32>,
    @location(1) at: vec2<f32>,
    @location(2) color: vec3<f32>,
) -> Model {
    let place = position + vec3<f32>(at, 0.0);
    return Model(scene.to_clip * vec4<f32>(place, 1.0), place, color);
}

@fragment
fn model_fragment(in: Model) -> @location(0) vec4<f32> {
    var normal = normalize(cross(dpdx(in.world), dpdy(in.world)));

    if dot(normal, scene.eye.xyz - in.world) < 0.0 {
        normal = -normal;
    }

    if in.world.z < scene.model.x {
        discard;
    }

    return vec4<f32>(lit(in.color, normal), scene.model.y);
}

// The lines of a print. Each is a ridge: two sides that lean against each other, and a point at both ends. The normals
// make it look round.

struct Ridge {
    @builtin(position) position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) @interpolate(flat) color: vec3<f32>,
}

@vertex
fn line_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) ends: vec4<f32>,
    @location(1) top: f32,
    @location(2) shape: u32,
) -> Ridge {
    let width = f32(shape & 0xfffu) * 0.001;
    let height = f32((shape >> 12u) & 0xfffu) * 0.001;
    let along = ends.zw - ends.xy;
    let forward = along / max(length(along), 1e-6);
    let left = vec2<f32>(-forward.y, forward.x);

    // 0 to 3 are at the start, 4 to 7 at the end: left, ridge, right and point.
    let is_end = index >= 4u;
    let outwards = select(-forward, forward, is_end);
    var place = select(ends.xy, ends.zw, is_end);
    var z = top - height;
    var normal = vec3<f32>(0.0, 0.0, 1.0);

    switch index & 3u {
        case 0u: {
            place += left * width * 0.5;
            normal = vec3<f32>(left, 0.25);
        }
        case 1u: {
            z = top;
        }
        case 2u: {
            place -= left * width * 0.5;
            normal = vec3<f32>(-left, 0.25);
        }
        default: {
            place += outwards * width * 0.5;
            normal = vec3<f32>(outwards, 0.25);
        }
    }

    return Ridge(scene.to_clip * vec4<f32>(place, z, 1.0), normal, scene.colors[shape >> 24u].rgb);
}

@fragment
fn line_fragment(in: Ridge) -> @location(0) vec4<f32> {
    return vec4<f32>(lit(in.color, normalize(in.normal)), 1.0);
}
