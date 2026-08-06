import { useMemo, useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import {
  ScatterChart,
  Scatter,
  XAxis,
  YAxis,
  ZAxis,
  CartesianGrid,
  Tooltip,
  ResponsiveContainer,
} from 'recharts';
import { SpatialScatter, type SpatialSpot } from '@/components/SpatialScatter';

export function SpatialTranscriptomicsViewer() {
  const [viewMode, setViewMode] = useState<'tissue' | 'umap' | 'genes'>('tissue');
  const [selectedGene, setSelectedGene] = useState('');
  const [selectedCluster, setSelectedCluster] = useState<string | null>(null);

  const mockGenes = ['GAD1', 'SLC17A7', 'AQP4', 'MOG', 'PDGFRA', 'CLDN5', 'THY1', 'SNAP25'];
  const mockClusters = ['Excitatory L2/3', 'Excitatory L4', 'Excitatory L5/6', 'Inhibitory', 'Astrocytes', 'Oligodendrocytes', 'OPCs', 'Endothelial', 'Microglia'];

  // Deterministic 3D spatial spots (tissue coordinates) with per-gene expression
  // so the 3D viewer and the UMAP embedding are stable per gene/cluster selection.
  const spots: SpatialSpot[] = useMemo(() => {
    const seed = mockGenes.indexOf(selectedGene);
    const s = seed < 0 ? 1 : seed + 1;
    return Array.from({ length: 400 }, (_, i) => {
      const x = (Math.sin(i * 12.9898 + s) * 43758.5453) % 1;
      const y = (Math.sin(i * 78.233 + s * 2.0) * 12543.123) % 1;
      const z = (Math.sin(i * 39.425 + s * 3.0) * 9871.77) % 1;
      const nx = (x - Math.floor(x)) * 4 - 2;
      const ny = (y - Math.floor(y)) * 3 - 1.5;
      const nz = (z - Math.floor(z)) * 3 - 1.5;
      const expr = 0.5 + 0.5 * Math.sin(i * 0.3 + s) * Math.cos(i * 0.11 + s);
      return { pos: [nx, ny, nz] as [number, number, number], expr };
    });
  }, [selectedGene]);

  // Deterministic UMAP embedding: one cluster cloud per cell type, colored.
  const umap = useMemo(() => {
    const seed = selectedCluster ? mockClusters.indexOf(selectedCluster) : -1;
    return mockClusters.flatMap((cluster, ci) => {
      const cx = (ci % 3) * 4 - 4;
      const cy = Math.floor(ci / 3) * 4 - 4;
      return Array.from({ length: 60 }, (_, i) => {
        const s = seed < 0 ? ci + 1 : seed + 1;
        const rx = (Math.sin(i * 1.7 + s) * 43758.5453) % 1;
        const ry = (Math.sin(i * 2.3 + s) * 12543.123) % 1;
        const jx = (rx - Math.floor(rx) - 0.5) * 2.2;
        const jy = (ry - Math.floor(ry) - 0.5) * 2.2;
        return { x: cx + jx, y: cy + jy, cluster, clusterIdx: ci };
      });
    });
  }, [selectedCluster]);

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Spatial Transcriptomics</h1>
        <div className="flex items-center space-x-4">
          <div className="flex space-x-1 bg-gray-100 dark:bg-gray-800 rounded-lg p-1">
            {(['tissue', 'umap', 'genes'] as const).map((mode) => (
              <button
                key={mode}
                onClick={() => setViewMode(mode)}
                className={`px-3 py-1.5 text-sm rounded-md transition-colors ${
                  viewMode === mode
                    ? 'bg-white dark:bg-gray-700 shadow-sm text-gray-900 dark:text-white'
                    : 'text-gray-600 dark:text-gray-300 hover:text-gray-900 dark:hover:text-white'
                }`}
              >
                {mode.charAt(0).toUpperCase() + mode.slice(1)}
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* Controls */}
      <Card>
        <CardHeader>
          <CardTitle>Spatial Data Controls</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Subject</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500">
                <option value="sub-001">Subject 001 (Visium)</option>
                <option value="sub-002">Subject 002 (MERFISH)</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Gene</label>
              <input
                type="text"
                value={selectedGene}
                onChange={(e) => setSelectedGene(e.target.value)}
                placeholder="Search gene (e.g., GAD1)..."
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                list="gene-suggestions"
              />
              <datalist id="gene-suggestions">
                {mockGenes.map(g => <option key={g} value={g} />)}
              </datalist>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Cluster</label>
              <select
                value={selectedCluster || ''}
                onChange={(e) => setSelectedCluster(e.target.value || null)}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
              >
                <option value="">All Clusters</option>
                {mockClusters.map(c => <option key={c} value={c}>{c}</option>)}
              </select>
            </div>
            <div className="flex items-end">
              <button className="w-full px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700 transition-colors">
                Update View
              </button>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Viewer */}
      <Card>
        <CardContent className="p-0">
          <div className="relative h-[500px] bg-gray-50 dark:bg-gray-900 rounded-lg overflow-hidden">
            {viewMode === 'tissue' && (
              <SpatialScatter spots={spots} />
            )}
            {viewMode === 'umap' && (
              <div className="h-full w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <ScatterChart>
                    <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                    <XAxis type="number" dataKey="x" stroke="#9ca3af" name="UMAP 1" tick={{ fontSize: 10 }} />
                    <YAxis type="number" dataKey="y" stroke="#9ca3af" name="UMAP 2" tick={{ fontSize: 10 }} />
                    <ZAxis range={[40, 40]} />
                    <Tooltip cursor={{ strokeDasharray: '3 3' }} />
                    <Scatter
                      data={umap}
                      fill="#0ea5e9"
                      fillOpacity={0.7}
                      shape={(p: { cx?: number; cy?: number }) =>
                        p.cx !== undefined && p.cy !== undefined ? (
                          <circle cx={p.cx} cy={p.cy} r={3} fill={`hsl(${(p as { clusterIdx?: number }).clusterIdx ?? 0 * 40}, 70%, 50%)`} />
                        ) : (
                          <></>
                        )
                      }
                    />
                  </ScatterChart>
                </ResponsiveContainer>
              </div>
            )}
            {viewMode === 'genes' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M13 10V3L4 14h7v7l9-11h-7z" />
                  </svg>
                  <p className="text-lg">Gene Expression Heatmap</p>
                  <p className="text-sm mt-1">Spatial expression patterns</p>
                </div>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Gene Expression & Cluster Info */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-6">
        <Card>
          <CardHeader>
            <CardTitle>Top Expressed Genes</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="space-y-2">
              {mockGenes.map((gene) => (
                <div key={gene} className="flex items-center justify-between p-2 bg-gray-50 dark:bg-gray-800 rounded">
                  <span className="font-mono text-sm">{gene}</span>
                  <div className="flex items-center space-x-2">
                    <div className="w-24 h-2 bg-gray-200 dark:bg-gray-700 rounded overflow-hidden">
                      <div className="h-full bg-primary-500" style={{ width: `${Math.random() * 100}%` }} />
                    </div>
                    <span className="text-sm text-gray-500 dark:text-gray-400 w-12 text-right">
                      {(Math.random() * 10).toFixed(1)}
                    </span>
                  </div>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Cluster Composition</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="space-y-2">
              {mockClusters.map((cluster, i) => (
                <div key={cluster} className="flex items-center justify-between p-2 bg-gray-50 dark:bg-gray-800 rounded">
                  <div className="flex items-center space-x-2">
                    <div className="w-3 h-3 rounded-full" style={{ backgroundColor: `hsl(${i * 40}, 70%, 50%)` }} />
                    <span className="text-sm">{cluster}</span>
                  </div>
                  <span className="text-sm font-medium text-gray-500 dark:text-gray-400">
                    {(Math.random() * 20 + 5).toFixed(1)}%
                  </span>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}