import { useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';

export function ConnectomeViewer() {
  const [viewMode, setViewMode] = useState<'3d' | 'matrix' | 'graph'>('3d');
  const [atlas, setAtlas] = useState<'desikan' | 'schaefer100' | 'schaefer400'>('desikan');
  const [edgeType, setEdgeType] = useState<'structural' | 'functional' | 'both'>('structural');
  const [threshold, setThreshold] = useState(0.2);

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Connectome Viewer</h1>
        <div className="flex items-center space-x-4">
          <div className="flex space-x-1 bg-gray-100 dark:bg-gray-800 rounded-lg p-1">
            {(['3d', 'matrix', 'graph'] as const).map((mode) => (
              <button
                key={mode}
                onClick={() => setViewMode(mode)}
                className={`px-3 py-1.5 text-sm rounded-md transition-colors ${
                  viewMode === mode
                    ? 'bg-white dark:bg-gray-700 shadow-sm text-gray-900 dark:text-white'
                    : 'text-gray-600 dark:text-gray-300 hover:text-gray-900 dark:hover:text-white'
                }`}
              >
                {mode.toUpperCase()}
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* Controls */}
      <Card>
        <CardHeader>
          <CardTitle>Visualization Controls</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Atlas</label>
              <select
                value={atlas}
                onChange={(e) => setAtlas(e.target.value as typeof atlas)}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
              >
                <option value="desikan">Desikan-Killiany (68 regions)</option>
                <option value="schaefer100">Schaefer 100</option>
                <option value="schaefer400">Schaefer 400</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Edge Type</label>
              <select
                value={edgeType}
                onChange={(e) => setEdgeType(e.target.value as typeof edgeType)}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
              >
                <option value="structural">Structural (DTI)</option>
                <option value="functional">Functional (fMRI)</option>
                <option value="both">Both</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Threshold</label>
              <input
                type="range"
                min="0"
                max="1"
                step="0.05"
                value={threshold}
                onChange={(e) => setThreshold(parseFloat(e.target.value))}
                className="w-full h-2 bg-gray-200 dark:bg-gray-700 rounded-lg appearance-none cursor-pointer accent-primary-500"
              />
              <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">{threshold.toFixed(2)}</p>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Subject</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500">
                <option value="sub-001">Subject 001</option>
                <option value="sub-002">Subject 002</option>
                <option value="sub-003">Subject 003</option>
              </select>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Viewer */}
      <Card>
        <CardContent className="p-0">
          <div className="relative h-[600px] bg-gray-50 dark:bg-gray-900 rounded-lg overflow-hidden">
            {viewMode === '3d' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M15 10l4.553-2.276A1 1 0 0121 8.618v6.764a1 1 0 01-1.447.894L15 14M5 18h8a2 2 0 002-2V8a2 2 0 00-2-2H5a2 2 0 00-2 2v8a2 2 0 002 2z" />
                  </svg>
                  <p className="text-lg">3D Brain Viewer</p>
                  <p className="text-sm mt-1">Three.js / WebGPU render target</p>
                  <p className="text-xs mt-2">Atlas: {atlas} | Edges: {edgeType} | Threshold: {threshold}</p>
                </div>
              </div>
            )}
            {viewMode === 'matrix' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M4 6h16M4 12h16M4 18h16" />
                  </svg>
                  <p className="text-lg">Connectivity Matrix</p>
                  <p className="text-sm mt-1">deck.gl heatmap layer</p>
                </div>
              </div>
            )}
            {viewMode === 'graph' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M13.828 10.172a4 4 0 00-5.656 0l-4 4a4 4 0 105.656 5.656l1.102-1.101m-.758-4.899a4 4 0 005.656 0l4-4a4 4 0 00-5.656-5.656l-1.1 1.1" />
                  </svg>
                  <p className="text-lg">Graph View</p>
                  <p className="text-sm mt-1">Force-directed layout</p>
                </div>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Metrics Panel */}
      <Card>
        <CardHeader>
          <CardTitle>Graph Metrics</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Small-Worldness</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">1.84</p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Modularity (Q)</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">0.42</p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Rich Club Coeff.</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">0.67</p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Global Efficiency</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">0.58</p>
            </div>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}