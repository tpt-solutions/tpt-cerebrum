import { useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';

export function SpatialTranscriptomicsViewer() {
  const [viewMode, setViewMode] = useState<'tissue' | 'umap' | 'genes'>('tissue');
  const [selectedGene, setSelectedGene] = useState('');
  const [selectedCluster, setSelectedCluster] = useState<string | null>(null);

  const mockGenes = ['GAD1', 'SLC17A7', 'AQP4', 'MOG', 'PDGFRA', 'CLDN5', 'THY1', 'SNAP25'];
  const mockClusters = ['Excitatory L2/3', 'Excitatory L4', 'Excitatory L5/6', 'Inhibitory', 'Astrocytes', 'Oligodendrocytes', 'OPCs', 'Endothelial', 'Microglia'];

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
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z" />
                  </svg>
                  <p className="text-lg">Tissue View</p>
                  <p className="text-sm mt-1">H&E / tissue image with spot overlay</p>
                  {selectedGene && <p className="text-xs mt-2 text-primary-600 dark:text-primary-400">Gene: {selectedGene}</p>}
                </div>
              </div>
            )}
            {viewMode === 'umap' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M9 19v-6a2 2 0 00-2-2H5a2 2 0 00-2 2v6a2 2 0 002 2h2a2 2 0 002-2zm0 0V9a2 2 0 012-2h2a2 2 0 012 2v10m-6 0a2 2 0 002 2h2a2 2 0 002-2m0 0V5a2 2 0 012-2h2a2 2 0 012 2v14a2 2 0 01-2 2h-2a2 2 0 01-2-2z" />
                  </svg>
                  <p className="text-lg">UMAP Embedding</p>
                  <p className="text-sm mt-1">Cell clusters colored by type</p>
                </div>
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