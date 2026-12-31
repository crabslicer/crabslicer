// SPDX-License-Identifier: AGPL-3.0-only

/** The colours of what is drawn on canvases, from the page's own. All are written #rrggbb in style.css. */
export interface Theme {
  body: string;
  accent: string;
  hole: string;
  grid: string;
}

export function readTheme(): Theme {
  const style = getComputedStyle(document.documentElement);
  const color = (name: string) => style.getPropertyValue(name).trim();

  return { body: color('--body'), accent: color('--accent'), hole: color('--hole'), grid: color('--grid') };
}

export function hexToRgb(hex: string): [number, number, number] {
  const value = Number.parseInt(hex.slice(1), 16);

  return [(value >> 16) / 255, ((value >> 8) & 255) / 255, (value & 255) / 255];
}
