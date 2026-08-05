import { useMemo } from 'react';
import DeckGL from '@deck.gl/react';
import { LineLayer, ScatterplotLayer } from '@deck.gl/layers';
import { OrthographicView } from '@deck.gl/core';

export interface EphysChannel {
  id: string;
  label: string;
}

interface EphysDeckViewerProps {
  channels: EphysChannel[];
  sampleRate: number;
  startSec: number;
  endSec: number;
  spikeTimes?: number[];
}

interface Segment {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  color: [number, number, number];
}

const LANE_HEIGHT = 1.4;
const AMPLITUDE = 0.5;
const MAX_SAMPLES = 600;

// Deterministic per-channel waveform so the viewer is reproducible and needs no
// backing store to render. Real data is streamed via `api.queryTimeSeries`
// (tpt-cerebrum-tsdb) once a session is ingested through the edge pipeline.
function channelWave(channelIdx: number, t: number): number {
  const f = 8 + channelIdx * 3;
  return (
    Math.sin(2 * Math.PI * f * t + channelIdx) * 0.6 +
    Math.sin(2 * Math.PI * (f / 2.3) * t) * 0.25 +
    (Math.sin(2 * Math.PI * 53 * t + channelIdx) * 0.05)
  );
}

const CHANNEL_HUES = [205, 280, 150, 30, 340, 100, 250, 10];

const VIEW = new OrthographicView({ id: 'ephys', flipY: false });

export function EphysDeckViewer({ channels, sampleRate, startSec, endSec, spikeTimes }: EphysDeckViewerProps) {
  const duration = Math.max(0.1, endSec - startSec);
  const samplesPerChannel = Math.min(MAX_SAMPLES, Math.max(50, Math.floor(sampleRate * duration)));

  const { segments, laneCenters } = useMemo(() => {
    const segs: Segment[] = [];
    const laneCenters: Record<string, number> = {};
    channels.forEach((ch, chIdx) => {
      const laneCenter = chIdx * LANE_HEIGHT;
      laneCenters[ch.id] = laneCenter;
      const hue = CHANNEL_HUES[chIdx % CHANNEL_HUES.length];
      const color: [number, number, number] = [
        Math.round(128 + 127 * Math.cos((hue * Math.PI) / 180)),
        Math.round(128 + 127 * Math.cos(((hue - 120) * Math.PI) / 180)),
        Math.round(128 + 127 * Math.cos(((hue + 120) * Math.PI) / 180)),
      ];
      let prevX = startSec;
      let prevY = laneCenter + channelWave(chIdx, 0) * AMPLITUDE;
      for (let s = 1; s <= samplesPerChannel; s++) {
        const t = startSec + (s / samplesPerChannel) * duration;
        const y = laneCenter + channelWave(chIdx, t) * AMPLITUDE;
        segs.push({ x0: prevX, y0: prevY, x1: t, y1: y, color });
        prevX = t;
        prevY = y;
      }
    });
    return { segments: segs, laneCenters };
  }, [channels, sampleRate, startSec, endSec, samplesPerChannel]);

  const spikes = useMemo(() => {
    if (!spikeTimes || spikeTimes.length === 0) return [];
    return spikeTimes
      .filter((t) => t >= startSec && t <= endSec)
      .map((t) => {
        const chIdx = Math.floor((t * 13) % Math.max(1, channels.length));
        return { x: t, y: (chIdx * LANE_HEIGHT) + AMPLITUDE, channel: channels[chIdx]?.id ?? '' };
      });
  }, [spikeTimes, startSec, endSec, channels]);

  const laneCount = Math.max(1, channels.length);
  const initialViewState = useMemo(
    () => ({
      target: [(startSec + endSec) / 2, ((laneCount - 1) * LANE_HEIGHT) / 2],
      zoom: Math.log2(900 / Math.max(1, duration * 40)),
      minZoom: -3,
      maxZoom: 6,
    }),
    [startSec, endSec, duration, laneCount],
  );

  const layers = [
    new LineLayer({
      id: 'waveforms',
      data: segments,
      getSourcePosition: (d: Segment) => [d.x0, d.y0],
      getTargetPosition: (d: Segment) => [d.x1, d.y1],
      getColor: (d: Segment) => [d.color[0], d.color[1], d.color[2], 220],
      getWidth: 1.5,
      widthUnits: 'pixels',
      pickable: true,
      updateTriggers: { getColor: channels.length, getSourcePosition: startSec },
    }),
    new ScatterplotLayer({
      id: 'spikes',
      data: spikes,
      getPosition: (d: { x: number; y: number; channel: string }) => [d.x, d.y],
      getRadius: 4,
      radiusUnits: 'pixels',
      getFillColor: [255, 90, 90, 255],
      pickable: true,
      visible: spikes.length > 0,
    }),
  ];

  return (
    <div className="relative h-full w-full">
      <DeckGL views={VIEW} initialViewState={initialViewState} controller layers={layers} />
      <div className="pointer-events-none absolute top-2 left-2 text-xs text-slate-300/80">
        {channels.length} channels · {sampleRate} Hz · deck.gl LineLayer
      </div>
      <div className="pointer-events-none absolute top-2 right-2 text-[10px] text-slate-400/70">
        {Object.entries(laneCenters)
          .map(([id, y]) => `${id}@${y.toFixed(1)}`)
          .join('  ')}
      </div>
    </div>
  );
}
