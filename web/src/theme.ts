// SPDX-License-Identifier: AGPL-3.0-only

import { INFILL_KINDS, SURFACE_KINDS, WALL_KINDS, type InfillKind, type SurfaceKind, type WallKind } from './messages';

type Kind = SurfaceKind | WallKind | InfillKind;

/** The colours of what is drawn on canvases, from the page's own. All are written #rrggbb in style.css. */
export interface Theme extends Record<Kind, string> {
  body: string;
  accent: string;
  ink: string;
  grid: string;
}

export function readTheme(): Theme {
  const style = getComputedStyle(document.documentElement);
  const color = (name: string) => style.getPropertyValue(name).trim();

  const kinds = Object.fromEntries([...SURFACE_KINDS, ...WALL_KINDS, ...INFILL_KINDS].map((kind) => [kind, color(`--${kind}`)]));

  return {
    ...(kinds as Record<Kind, string>),
    body: color('--body'),
    accent: color('--accent'),
    ink: color('--ink'),
    grid: color('--grid'),
  };
}

export function hexToRgb(hex: string): [number, number, number] {
  const value = Number.parseInt(hex.slice(1), 16);

  return [(value >> 16) / 255, ((value >> 8) & 255) / 255, (value & 255) / 255];
}
