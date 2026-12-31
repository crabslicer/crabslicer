// SPDX-License-Identifier: AGPL-3.0-only

/** One layer seen from above. */

import { outlineArea, type Sliced } from './messages';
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
    this.layer = sliced.layerEnds.length - 1;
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

    const { points, outlineEnds, layerEnds } = sliced;
    const solid = new Path2D();
    const outer = new Path2D();
    const holes = new Path2D();

    for (let outline = this.layer ? layerEnds[this.layer - 1] : 0; outline < layerEnds[this.layer]; outline++) {
      const start = outline ? outlineEnds[outline - 1] : 0;
      const end = outlineEnds[outline];
      const path = new Path2D();

      for (let point = start; point < end; point++) {
        path.lineTo(points[2 * point], points[2 * point + 1]);
      }

      path.closePath();
      solid.addPath(path);
      (outlineArea(sliced, outline) >= 0 ? outer : holes).addPath(path);
    }

    // Holes run the other way round, so they are left empty.
    context.globalAlpha = 0.2;
    context.fillStyle = theme.accent;
    context.fill(solid, 'nonzero');
    context.globalAlpha = 1;

    context.lineJoin = 'round';
    context.lineWidth = 2 / zoom;
    context.strokeStyle = theme.accent;
    context.stroke(outer);
    context.strokeStyle = theme.hole;
    context.stroke(holes);
  }
}
