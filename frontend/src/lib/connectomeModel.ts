export type AtlasId = 'desikan' | 'schaefer100' | 'schaefer400';
export type EdgeKind = 'structural' | 'functional' | 'both';

export const ATLAS_SIZE: Record<AtlasId, number> = {
  desikan: 68,
  schaefer100: 100,
  schaefer400: 400,
};

export interface ConnectomeModel {
  n: number;
  nodes: [number, number, number][];
  edgePositions: number[];
  edgeCount: number;
  /** Symmetric weight matrix in row-major order, entries in [0,1). */
  weights: number[];
}

// Deterministic hash -> [0,1) so generated connectivity is stable per (atlas, subject).
export function hash01(a: number, b: number, seed: number): number {
  let h = (a * 374761393 + b * 668265263 + seed * 2147483647) >>> 0;
  h = (h ^ (h >>> 13)) * 1274126177;
  h = h >>> 0;
  return h / 4294967296;
}

// Fibonacci-sphere layout gives a stable, non-overlapping 3D placement for every
// region index. This is a *schematic* anatomical layout (the real pipeline feeds
// MNI152 centroids from `tpt-cerebrum-dicom`); it keeps the interactive viewer
// honest about geometry while the backend streams true coordinates later.
export function fibonacciSphere(n: number, i: number, radius = 2.2): [number, number, number] {
  const golden = Math.PI * (3 - Math.sqrt(5));
  const y = 1 - (i / Math.max(1, n - 1)) * 2;
  const r = Math.sqrt(Math.max(0, 1 - y * y));
  const theta = golden * i;
  return [Math.cos(theta) * r * radius, y * radius, Math.sin(theta) * r * radius];
}

export function buildModel(
  atlas: AtlasId,
  edgeType: EdgeKind,
  threshold: number,
  subjectId: string,
): ConnectomeModel {
  const n = ATLAS_SIZE[atlas];
  const seed = subjectId.split('').reduce((acc, c) => acc + c.charCodeAt(0), 0) % 997;

  const nodes: [number, number, number][] = [];
  for (let i = 0; i < n; i++) nodes.push(fibonacciSphere(n, i));

  const structuralSeed = seed + 1;
  const functionalSeed = seed + 7;

  const weights = new Array<number>(n * n).fill(0);
  const edgePositions: number[] = [];
  let edgeCount = 0;
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      let w = 0;
      if (edgeType === 'structural' || edgeType === 'both') {
        w = Math.max(w, hash01(i, j, structuralSeed));
      }
      if (edgeType === 'functional' || edgeType === 'both') {
        w = Math.max(w, hash01(j, i, functionalSeed));
      }
      weights[i * n + j] = w;
      weights[j * n + i] = w;
      if (w > 1 - threshold * 0.9) {
        const a = nodes[i];
        const b = nodes[j];
        edgePositions.push(a[0], a[1], a[2], b[0], b[1], b[2]);
        edgeCount++;
      }
    }
  }

  return { n, nodes, edgePositions, edgeCount, weights };
}
