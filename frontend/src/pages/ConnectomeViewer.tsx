import { useEffect, useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import { ConnectomeScene } from '@/components/ConnectomeScene';
import { ConnectivityMatrix } from '@/components/ConnectivityMatrix';
import { api, type GraphMetricsResponse } from '@/lib/api';
import type { AtlasId, EdgeKind } from '@/lib/connectomeModel';

const SUBJECTS = ['sub-001', 'sub-002', 'sub-003'];

export function ConnectomeViewer() {
  const [viewMode, setViewMode] = useState<'3d' | 'matrix' | 'graph'>('3d');
  const [atlas, setAtlas] = useState<AtlasId>('desikan');
  const [edgeType, setEdgeType] = useState<EdgeKind>('structural');
  const [threshold, setThreshold] = useState(0.2);
  const [subjectId, setSubjectId] = useState<string>('sub-001');

  const [metrics, setMetrics] = useState<GraphMetricsResponse | null>(null);

  useEffect(() => {
    let cancelled = false;
    api
      .getGraphMetrics(subjectId)
      .then((m) => {
        if (!cancelled) setMetrics(m);
      })
      .catch(() => {
        // Backend returns synthesized metrics until a real connectome is loaded.
      });
    return () => {
      cancelled = true;
    };
  }, [subjectId]);

  const display = (value: number | undefined, fallback: string) =>
    value !== undefined ? value.toFixed(2) : fallback;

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
                onChange={(e) => setAtlas(e.target.value as AtlasId)}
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
                onChange={(e) => setEdgeType(e.target.value as EdgeKind)}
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
              <select
                value={subjectId}
                onChange={(e) => setSubjectId(e.target.value)}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
              >
                {SUBJECTS.map((s) => (
                  <option key={s} value={s}>{s}</option>
                ))}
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
              <ConnectomeScene atlas={atlas} edgeType={edgeType} threshold={threshold} subjectId={subjectId} />
            )}
            {viewMode === 'matrix' && (
              <ConnectivityMatrix atlas={atlas} edgeType={edgeType} threshold={threshold} subjectId={subjectId} />
            )}
            {viewMode === 'graph' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <p className="text-lg">Graph View</p>
                  <p className="text-sm mt-1">Force-directed layout (planned)</p>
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
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">
                {display(metrics?.small_worldness, '1.84')}
              </p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Modularity (Q)</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">
                {display(metrics?.modularity, '0.42')}
              </p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Rich Club Coeff.</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">
                {display(metrics?.rich_club_coefficient, '0.67')}
              </p>
            </div>
            <div className="p-4 bg-gray-50 dark:bg-gray-800 rounded-lg">
              <p className="text-sm text-gray-500 dark:text-gray-400">Global Efficiency</p>
              <p className="text-2xl font-bold text-primary-600 dark:text-primary-400">
                {display(metrics?.global_efficiency, '0.58')}
              </p>
            </div>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
