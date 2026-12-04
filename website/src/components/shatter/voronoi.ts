export interface GlassShard {
  points: [number, number][];
  cx: number;
  cy: number;
  vx: number;
  vy: number;
  vr: number;
  delay: number;
  tint: string;
  edge: string;
}

const ACCENT_EDGES = ["#2b65ff", "#2e6aff", "#60a5fa", "#93c5fd"];

/**
 * Generates ~35 radial glass shards covering the viewport, clustered around (ox, oy).
 */
export function generateGlassShards(
  width: number,
  height: number,
  ox: number,
  oy: number,
  isDark: boolean,
): GlassShard[] {
  const maxR = Math.hypot(Math.max(ox, width - ox), Math.max(oy, height - oy)) + 40;
  const rings = [0.12, 0.28, 0.52, 0.82, 1.15].map((f) => f * maxR);
  const sectors = 8; // 8 sectors * 4.5 bands ~= 36 shards

  const grid: [number, number][][] = [];
  for (let rIdx = 0; rIdx < rings.length; rIdx++) {
    const row: [number, number][] = [];
    const baseR = rings[rIdx];
    for (let s = 0; s < sectors; s++) {
      const jitterA = ((rIdx * 7 + s * 13) % 11 - 5) * 0.04;
      const jitterR = (((rIdx * 5 + s * 17) % 9) - 4) * 0.04 * baseR;
      const angle = (s / sectors) * Math.PI * 2 + jitterA;
      const rad = baseR + jitterR;
      row.push([ox + Math.cos(angle) * rad, oy + Math.sin(angle) * rad]);
    }
    grid.push(row);
  }

  const shards: GlassShard[] = [];
  const baseFill = isDark ? "rgba(0, 0, 0, 0.88)" : "rgba(252, 252, 252, 0.9)";
  const altFill = isDark ? "rgba(15, 15, 15, 0.84)" : "rgba(250, 250, 250, 0.86)";

  // Inner core triangles
  for (let s = 0; s < sectors; s++) {
    const next = (s + 1) % sectors;
    const pts: [number, number][] = [[ox, oy], grid[0][s], grid[0][next]];
    shards.push(buildShard(pts, ox, oy, maxR, s, 0, baseFill));
  }

  // Outer quad bands (~32 shards)
  for (let rIdx = 0; rIdx < rings.length - 1; rIdx++) {
    for (let s = 0; s < sectors; s++) {
      const next = (s + 1) % sectors;
      const pts: [number, number][] = [
        grid[rIdx][s],
        grid[rIdx + 1][s],
        grid[rIdx + 1][next],
        grid[rIdx][next],
      ];
      shards.push(buildShard(pts, ox, oy, maxR, s, rIdx + 1, (rIdx + s) % 2 === 0 ? baseFill : altFill));
    }
  }

  return shards;
}

function buildShard(
  points: [number, number][],
  ox: number,
  oy: number,
  maxR: number,
  sector: number,
  ring: number,
  tint: string,
): GlassShard {
  const cx = points.reduce((acc, p) => acc + p[0], 0) / points.length;
  const cy = points.reduce((acc, p) => acc + p[1], 0) / points.length;
  const dx = cx - ox;
  const dy = cy - oy;
  const dist = Math.hypot(dx, dy) || 1;
  const speed = 140 + (1 - Math.min(dist / maxR, 1)) * 220;

  return {
    points,
    cx,
    cy,
    vx: (dx / dist) * speed,
    vy: (dy / dist) * speed + 90, // slight gravity pull
    vr: ((sector % 2 === 0 ? 1 : -1) * (0.25 + (ring % 3) * 0.18)),
    delay: Math.min((dist / maxR) * 0.18, 0.16),
    tint,
    edge: ACCENT_EDGES[(sector + ring) % ACCENT_EDGES.length],
  };
}
