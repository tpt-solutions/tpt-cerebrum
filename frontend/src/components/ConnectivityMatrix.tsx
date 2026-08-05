import { useMemo } from 'react';
import DeckGL from '@deck.gl/react';
import { ScatterplotLayer } from '@deck.gl/layers';
import { OrthographicView } from '@deck.gl/core';
import { buildModel, type AtlasId, type EdgeKind } from '@/lib/connectomeModel';

interface ConnectivityMatrixProps {
  atlas: AtlasId;
  edgeType: EdgeKind;
  threshold: number;
  subjectId: string;
}

interface Cell {
  x: number;
  y: number;
  weight: number;
}

const VIEW = new OrthographicView({ id: 'matrix', flipY: false });

export function ConnectivityMatrix({ atlas, edgeType, threshold, subjectId }: ConnectivityMatrixProps) {
  const model = useMemo(
    () => buildModel(atlas, edgeType, threshold, subjectId),
    [atlas, edgeType, threshold, subjectId],
  );

  const cells = useMemo<Cell[]>(() => {
    const out: Cell[] = [];
    const t = 1 - threshold * 0.9;
    for (let i = 0; i < model.n; i++) {
      for (let j = 0; j < model.n; j++) {
        const w = model.weights[i * model.n + j];
        if (w > t) out.push({ x: j, y: model.n - 1 - i, weight: w });
      }
    }
    return out;
  }, [model, threshold]);

  const initialViewState = useMemo(
    () => ({
      target: [(model.n - 1) / 2, (model.n - 1) / 2, 0],
      zoom: Math.log2(600 / Math.max(1, model.n)) ,
      minZoom: -2,
      maxZoom: 4,
    }),
    [model.n],
  );

  const layers = [
    new ScatterplotLayer({
      id: 'matrix-cells',
      data: cells,
      getPosition: (d: Cell) => [d.x, d.y, 0],
      getRadius: (d: Cell) => 0.35 + d.weight * 0.4,
      radiusUnits: 'common',
      radiusMinPixels: 1,
      radiusMaxPixels: 14,
      getFillColor: (d: Cell) => {
        const v = Math.floor(d.weight * 255);
        return [v, 120, 255 - v, 220];
      },
      pickable: true,
      updateTriggers: {
        getRadius: threshold,
        getFillColor: threshold,
      },
    }),
  ];

  return (
    <div className="relative h-full w-full">
      <DeckGL views={VIEW} initialViewState={initialViewState} controller layers={layers} />
      <div className="pointer-events-none absolute bottom-2 left-2 text-xs text-slate-300/80">
        {model.n}×{model.n} connectivity matrix · {cells.length} cells &gt; {threshold.toFixed(2)}
      </div>
    </div>
  );
}
