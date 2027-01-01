// SPDX-License-Identifier: AGPL-3.0-only

/** The layers as they would stack on the bed: each outline a strip one layer high. */

import type { Sliced } from './messages';
import { hexToRgb, type Theme } from './theme';

const WALL_VERTEX = `#version 300 es
layout(location = 0) in vec4 segment;
layout(location = 1) in float layer;
uniform mat4 camera;
uniform float layerHeight;
uniform float firstLayerHeight;
uniform int current;
out vec3 position;
out vec2 outward;
out float up;
flat out int isCurrent;

void main() {
  // Two triangles, from the vertex's number: x along the outline, y up the layer.
  vec2 corner = vec2(gl_VertexID == 1 || gl_VertexID == 2 || gl_VertexID == 4,
                     gl_VertexID == 2 || gl_VertexID == 4 || gl_VertexID == 5);
  vec2 along = segment.zw - segment.xy;
  float below = layer + corner.y;
  float height = below > 0.0 ? firstLayerHeight + (below - 1.0) * layerHeight : 0.0;
  position = vec3(mix(segment.xy, segment.zw, corner.x), height);
  outward = vec2(along.y, -along.x);
  up = corner.y;
  isCurrent = int(int(layer) == current);
  gl_Position = camera * vec4(position, 1.0);
}`;

const WALL_FRAGMENT = `#version 300 es
precision highp float;
in vec3 position;
in vec2 outward;
in float up;
flat in int isCurrent;
uniform vec3 eye;
uniform vec3 body;
uniform vec3 accent;
out vec4 color;

void main() {
  vec3 normal = vec3(normalize(outward + vec2(1e-9, 0.0)), 0.0);
  vec3 toEye = normalize(eye - position);
  bool isInside = dot(normal, toEye) < 0.0;
  vec3 facing = isInside ? -normal : normal;

  float light = 0.42 + 0.34 * max(dot(facing, normalize(vec3(-0.45, -0.8, 0.4))), 0.0) + 0.3 * abs(dot(facing, toEye));

  // The groove between two layers, gone once layers are too thin on screen to tell apart.
  float pixels = 1.0 / max(fwidth(up), 1e-5);
  float groove = smoothstep(0.0, 0.3, min(up, 1.0 - up));
  light *= mix(1.0, mix(0.72, 1.0, groove), smoothstep(2.0, 6.0, pixels));

  if (isInside) light *= 0.55;

  color = vec4(isCurrent == 1 ? accent * (0.75 + 0.3 * light) : body * light, 1.0);
}`;

const LINE_VERTEX = `#version 300 es
layout(location = 0) in vec3 position;
uniform mat4 camera;
void main() { gl_Position = camera * vec4(position, 1.0); }`;

const LINE_FRAGMENT = `#version 300 es
precision mediump float;
uniform vec4 line;
out vec4 color;
void main() { color = line; }`;

const FLOATS_PER_SEGMENT = 5;

export class View3d {
  private gl: WebGL2RenderingContext;
  private wall: WebGLProgram;
  private line: WebGLProgram;
  private wallArray: WebGLVertexArrayObject;
  private wallBuffer: WebGLBuffer;
  private gridArray: WebGLVertexArrayObject;
  private gridBuffer: WebGLBuffer;
  private gridVertices = 0;

  private sliced: Sliced | undefined;
  /** For each layer, how many segments there are up to and including it. */
  private segmentEnds = new Uint32Array();
  private layer = 0;

  private azimuth = -0.9;
  private elevation = 0.5;
  private distance = 100;
  private target: [number, number, number] = [0, 0, 0];
  private frame = 0;

  constructor(
    private canvas: HTMLCanvasElement,
    private theme: Theme,
  ) {
    const gl = canvas.getContext('webgl2', { antialias: true, alpha: true });

    if (!gl) {
      throw new Error('This browser cannot draw in 3D (it has no WebGL 2).');
    }

    this.gl = gl;
    this.wall = link(gl, WALL_VERTEX, WALL_FRAGMENT);
    this.line = link(gl, LINE_VERTEX, LINE_FRAGMENT);

    this.wallArray = gl.createVertexArray();
    this.wallBuffer = gl.createBuffer();
    gl.bindVertexArray(this.wallArray);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.wallBuffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 4, gl.FLOAT, false, FLOATS_PER_SEGMENT * 4, 0);
    gl.vertexAttribDivisor(0, 1);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 1, gl.FLOAT, false, FLOATS_PER_SEGMENT * 4, 16);
    gl.vertexAttribDivisor(1, 1);

    this.gridArray = gl.createVertexArray();
    this.gridBuffer = gl.createBuffer();
    gl.bindVertexArray(this.gridArray);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.gridBuffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

    this.listen();
    new ResizeObserver(() => this.draw()).observe(canvas);
  }

  setTheme(theme: Theme): void {
    this.theme = theme;
    this.draw();
  }

  show(sliced: Sliced, resetCamera: boolean): void {
    const { gl } = this;
    const { points, outlineEnds, layerEnds } = sliced.regions;

    // A closed outline has as many segments as points.
    const segments = new Float32Array((points.length / 2) * FLOATS_PER_SEGMENT);
    this.segmentEnds = new Uint32Array(layerEnds.length);
    let at = 0;
    let first = 0;
    let outline = 0;

    for (let layer = 0; layer < layerEnds.length; layer++) {
      for (; outline < layerEnds[layer]; outline++) {
        const end = outlineEnds[outline];

        for (let point = first; point < end; point++) {
          const next = point + 1 < end ? point + 1 : first;
          segments[at++] = points[2 * point];
          segments[at++] = points[2 * point + 1];
          segments[at++] = points[2 * next];
          segments[at++] = points[2 * next + 1];
          segments[at++] = layer;
        }

        first = end;
      }

      this.segmentEnds[layer] = first;
    }

    gl.bindBuffer(gl.ARRAY_BUFFER, this.wallBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, segments, gl.STATIC_DRAW);

    this.sliced = sliced;
    this.layer = layerEnds.length - 1;

    if (resetCamera) {
      this.buildGrid(sliced.size);
      this.resetCamera();
    }

    this.draw();
  }

  setLayer(layer: number): void {
    this.layer = layer;
    this.draw();
  }

  resetCamera(): void {
    if (!this.sliced) return;

    const [width, depth, height] = this.sliced.size;
    this.target = [0, 0, height * 0.45];
    this.distance = Math.max(Math.hypot(width, depth, height), 1) * 1.75;
    this.azimuth = -0.9;
    this.elevation = 0.5;
    this.draw();
  }

  /** Lines a centimetre apart, or ten for a large model. */
  private buildGrid([width, depth]: [number, number, number]): void {
    const { gl } = this;
    const longest = Math.max(width, depth);
    const step = longest > 300 ? 100 : longest < 15 ? 1 : 10;
    const count = Math.ceil((longest * 0.8) / step) + 1;
    const edge = count * step;
    const lines: number[] = [];

    for (let index = -count; index <= count; index++) {
      lines.push(index * step, -edge, 0, index * step, edge, 0, -edge, index * step, 0, edge, index * step, 0);
    }

    gl.bindBuffer(gl.ARRAY_BUFFER, this.gridBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(lines), gl.STATIC_DRAW);
    this.gridVertices = lines.length / 3;
  }

  private draw(): void {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  private paint(): void {
    const { gl, canvas, theme } = this;
    const scale = Math.min(devicePixelRatio, 2);
    const width = Math.max(1, Math.round(canvas.clientWidth * scale));
    const height = Math.max(1, Math.round(canvas.clientHeight * scale));

    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }

    gl.viewport(0, 0, width, height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (!this.sliced) return;

    const eye = this.eye();
    const camera = cameraMatrix(eye, this.target, width / height, this.distance);

    gl.enable(gl.DEPTH_TEST);

    gl.useProgram(this.wall);
    gl.uniformMatrix4fv(gl.getUniformLocation(this.wall, 'camera'), false, camera);
    const { layerHeight, firstLayerHeight } = this.sliced.settings;
    gl.uniform1f(gl.getUniformLocation(this.wall, 'layerHeight'), layerHeight);
    gl.uniform1f(gl.getUniformLocation(this.wall, 'firstLayerHeight'), firstLayerHeight);
    gl.uniform1i(gl.getUniformLocation(this.wall, 'current'), this.layer);
    gl.uniform3fv(gl.getUniformLocation(this.wall, 'eye'), eye);
    gl.uniform3fv(gl.getUniformLocation(this.wall, 'body'), hexToRgb(theme.body));
    gl.uniform3fv(gl.getUniformLocation(this.wall, 'accent'), hexToRgb(theme.accent));
    gl.bindVertexArray(this.wallArray);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, this.segmentEnds[this.layer] ?? 0);

    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(this.line);
    gl.uniformMatrix4fv(gl.getUniformLocation(this.line, 'camera'), false, camera);
    gl.uniform4fv(gl.getUniformLocation(this.line, 'line'), [...hexToRgb(theme.grid), 1]);
    gl.bindVertexArray(this.gridArray);
    gl.drawArrays(gl.LINES, 0, this.gridVertices);
    gl.disable(gl.BLEND);
  }

  private eye(): [number, number, number] {
    const flat = Math.cos(this.elevation) * this.distance;

    return [
      this.target[0] + Math.cos(this.azimuth) * flat,
      this.target[1] + Math.sin(this.azimuth) * flat,
      this.target[2] + Math.sin(this.elevation) * this.distance,
    ];
  }

  private turn(x: number, y: number): void {
    this.azimuth -= x;
    this.elevation = Math.min(1.55, Math.max(-0.3, this.elevation + y));
    this.draw();
  }

  private zoom(factor: number): void {
    const size = this.sliced ? Math.max(Math.hypot(...this.sliced.size), 1) : 100;
    this.distance = Math.min(size * 10, Math.max(size * 0.05, this.distance * factor));
    this.draw();
  }

  /** Drag to turn, right-drag or two fingers to move, wheel or pinch to zoom, arrows and +/- from the keyboard. */
  private listen(): void {
    const { canvas } = this;
    const pointers = new Map<number, { x: number; y: number }>();

    canvas.addEventListener('contextmenu', (event) => event.preventDefault());

    canvas.addEventListener('pointerdown', (event) => {
      canvas.setPointerCapture(event.pointerId);
      pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    });

    const release = (event: PointerEvent) => pointers.delete(event.pointerId);
    canvas.addEventListener('pointerup', release);
    canvas.addEventListener('pointercancel', release);

    canvas.addEventListener('pointermove', (event) => {
      const before = pointers.get(event.pointerId);
      if (!before) return;

      const x = event.clientX - before.x;
      const y = event.clientY - before.y;
      const other = [...pointers].find(([id]) => id !== event.pointerId)?.[1];
      pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });

      if (other) {
        const apart = Math.hypot(before.x - other.x, before.y - other.y);
        const nowApart = Math.hypot(event.clientX - other.x, event.clientY - other.y);
        this.zoom(Math.max(apart, 1) / Math.max(nowApart, 1));
        this.move(x / 2, y / 2);
      } else if (event.buttons & 2 || event.shiftKey) {
        this.move(x, y);
      } else {
        this.turn(x * 0.008, y * 0.008);
      }
    });

    canvas.addEventListener(
      'wheel',
      (event) => {
        event.preventDefault();
        this.zoom(Math.exp(Math.max(-60, Math.min(60, event.deltaY)) * 0.004));
      },
      { passive: false },
    );

    canvas.addEventListener('dblclick', () => this.resetCamera());

    canvas.addEventListener('keydown', (event) => {
      const keys: Record<string, () => void> = {
        ArrowLeft: () => this.turn(-0.12, 0),
        ArrowRight: () => this.turn(0.12, 0),
        ArrowUp: () => this.turn(0, 0.12),
        ArrowDown: () => this.turn(0, -0.12),
        '+': () => this.zoom(0.88),
        '=': () => this.zoom(0.88),
        '-': () => this.zoom(1.14),
        '0': () => this.resetCamera(),
      };

      const action = keys[event.key];
      if (!action || event.metaKey || event.ctrlKey) return;

      event.preventDefault();
      action();
    });
  }

  private move(x: number, y: number): void {
    const perPixel = this.distance / this.canvas.clientHeight;
    const lean = Math.sin(this.elevation);

    this.target[0] += (Math.sin(this.azimuth) * x - Math.cos(this.azimuth) * lean * y) * perPixel;
    this.target[1] += (-Math.cos(this.azimuth) * x - Math.sin(this.azimuth) * lean * y) * perPixel;
    this.target[2] += Math.cos(this.elevation) * y * perPixel;
    this.draw();
  }
}

function link(gl: WebGL2RenderingContext, vertex: string, fragment: string): WebGLProgram {
  const program = gl.createProgram();

  for (const [type, source] of [
    [gl.VERTEX_SHADER, vertex],
    [gl.FRAGMENT_SHADER, fragment],
  ] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);

    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(shader) ?? 'a shader did not compile');
    }

    gl.attachShader(program, shader);
  }

  gl.linkProgram(program);

  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    throw new Error(gl.getProgramInfoLog(program) ?? 'the shaders did not link');
  }

  return program;
}

type Vector = [number, number, number];

/** Looks from `eye` to `target` with z up, about 40 degrees high, column by column as WebGL reads it. */
function cameraMatrix(eye: Vector, target: Vector, aspect: number, distance: number): Float32Array {
  const back = unit([eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]]);
  const right = unit([-back[1], back[0], 0]);
  const up: Vector = [back[1] * right[2] - back[2] * right[1], back[2] * right[0] - back[0] * right[2], back[0] * right[1] - back[1] * right[0]];

  // A narrow window would cut the model's sides off, so it is seen from a wider angle.
  const focal = (1 / Math.tan(0.35)) * Math.min(1, aspect);
  const near = distance * 0.02;
  const far = distance * 40;
  const depth = (far + near) / (near - far);
  const offset = (2 * far * near) / (near - far);

  const dot = (axis: Vector) => -(axis[0] * eye[0] + axis[1] * eye[1] + axis[2] * eye[2]);
  const x = focal / aspect;
  const moved: Vector = [dot(right), dot(up), dot(back)];

  return new Float32Array([
    right[0] * x, up[0] * focal, back[0] * depth, -back[0],
    right[1] * x, up[1] * focal, back[1] * depth, -back[1],
    right[2] * x, up[2] * focal, back[2] * depth, -back[2],
    moved[0] * x, moved[1] * focal, moved[2] * depth + offset, -moved[2],
  ]);
}

function unit([x, y, z]: Vector): Vector {
  const length = Math.hypot(x, y, z) || 1;

  return [x / length, y / length, z / length];
}
