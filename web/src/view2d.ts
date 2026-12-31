// SPDX-License-Identifier: AGPL-3.0-only

/** One layer seen from above, coloured by what is above and below each part. */

import { outlinesOf, SURFACE_KINDS, type Outlines, type Sliced } from './messages';
import type { Theme } from './theme';

export class View2d {
  private sliced: Sliced | undefined;
  private layer = 0;
  private frame = 0;

  constructor(
    private canvas: HTMLCanvasElement,
    private theme: Theme,
  ) {
    new ResizeObserver(() => this.draw()).observe(canvas);
  }

  setTheme(theme: Theme): void {
    this.theme = theme;
    this.draw();
  }

  show(sliced: Sliced): void {
    this.sliced = sliced;
    this.layer = sliced.regions.layerEnds.length - 1;
    this.draw();
  }

  setLayer(layer: number): void {
    this.layer = layer;
    this.draw();
  }

  private draw(): void {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  private paint(): void {
    const { canvas, sliced, theme } = this;
    const context = canvas.getContext('2d')!;
    const scale = Math.min(devicePixelRatio, 2);
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;

    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);

    if (!sliced) return;

    // The whole model's size sets the zoom, so that layers can be compared.
    const margin = 18;
    const zoom = Math.min((width - 2 * margin) / sliced.size[0], (height - 2 * margin) / sliced.size[1]);
    context.setTransform(scale * zoom, 0, 0, -scale * zoom, (width / 2) * scale, (height / 2) * scale);

    const { surfaces, surfaceKinds, regions } = sliced;
    const areas = SURFACE_KINDS.map(() => new Path2D());

    for (const outline of outlinesOf(surfaces, this.layer)) {
      areas[surfaceKinds[outline]].addPath(outlinePath(surfaces, outline));
    }

    // Holes run the other way round, so they are left empty.
    areas.forEach((area, kind) => {
      context.fillStyle = theme[SURFACE_KINDS[kind]];
      context.fill(area, 'nonzero');
    });

    context.lineJoin = 'round';
    context.lineWidth = 1.5 / zoom;
    context.strokeStyle = theme.ink;

    for (const outline of outlinesOf(regions, this.layer)) {
      context.stroke(outlinePath(regions, outline));
    }
  }
}

function outlinePath({ points, outlineEnds }: Outlines, outline: number): Path2D {
  const path = new Path2D();

  for (let point = outline ? outlineEnds[outline - 1] : 0; point < outlineEnds[outline]; point++) {
    path.lineTo(points[2 * point], points[2 * point + 1]);
  }

  path.closePath();

  return path;
}
