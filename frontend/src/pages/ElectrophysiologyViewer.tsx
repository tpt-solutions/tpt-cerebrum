import { useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import { LineChart, Line, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer } from 'recharts';

export function ElectrophysiologyViewer() {
  const [viewMode, setViewMode] = useState<'timeseries' | 'spectrogram' | 'spikes'>('timeseries');
  const [selectedChannels, setSelectedChannels] = useState<string[]>(['ch_0', 'ch_1', 'ch_2']);
  const [timeRange, setTimeRange] = useState<[number, number]>([0, 10]);

  // Mock time series data
  const generateMockData = (channels: string[], duration: number, sampleRate: number) => {
    const points = duration * sampleRate;
    return channels.map((ch, chIdx) => 
      Array.from({ length: Math.min(points, 1000) }, (_, i) => ({
        time: i / sampleRate,
        value: Math.sin(i * 0.1 + chIdx) * 50 + Math.random() * 20,
        channel: ch,
      }))
    ).flat();
  };

  const mockData = generateMockData(selectedChannels, 10, 1000);

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Electrophysiology Viewer</h1>
        <div className="flex items-center space-x-4">
          <div className="flex space-x-1 bg-gray-100 dark:bg-gray-800 rounded-lg p-1">
            {(['timeseries', 'spectrogram', 'spikes'] as const).map((mode) => (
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
          <CardTitle>Recording Controls</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-4">
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Subject</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500">
                <option value="sub-001">Subject 001 (Neuropixels)</option>
                <option value="sub-002">Subject 002 (EEG 64-ch)</option>
                <option value="sub-003">Subject 003 (ECoG)</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Session</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500">
                <option value="ses-01">Session 01 - Resting State</option>
                <option value="ses-02">Session 02 - Task</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Channels</label>
              <select
                multiple
                value={selectedChannels}
                onChange={(e) => {
                  const options = Array.from(e.target.selectedOptions, opt => opt.value);
                  setSelectedChannels(options);
                }}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500 h-24"
              >
                {Array.from({ length: 32 }, (_, i) => `ch_${i}`).map(ch => (
                  <option key={ch} value={ch}>{ch.toUpperCase()}</option>
                ))}
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Time Range (s)</label>
              <div className="flex space-x-2">
                <input
                  type="number"
                  value={timeRange[0]}
                  onChange={(e) => setTimeRange([parseFloat(e.target.value), timeRange[1]])}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                  min="0"
                  step="0.1"
                />
                <span className="flex items-center text-gray-500">to</span>
                <input
                  type="number"
                  value={timeRange[1]}
                  onChange={(e) => setTimeRange([timeRange[0], parseFloat(e.target.value)])}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                  min="0"
                  step="0.1"
                />
              </div>
            </div>
            <div className="flex items-end">
              <button className="w-full px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700 transition-colors">
                Load Data
              </button>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Viewer */}
      <Card>
        <CardContent className="p-0">
          <div className="relative h-[500px] bg-gray-50 dark:bg-gray-900 rounded-lg overflow-hidden">
            {viewMode === 'timeseries' && (
              <div className="h-full p-4">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart data={mockData}>
                    <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                    <XAxis dataKey="time" stroke="#9ca3af" tick={{ fontSize: 10 }} />
                    <YAxis stroke="#9ca3af" tick={{ fontSize: 10 }} />
                    <Tooltip />
                    {selectedChannels.map((ch, idx) => (
                      <Line
                        key={ch}
                        type="monotone"
                        dataKey="value"
                        data={mockData.filter(d => d.channel === ch)}
                        stroke={`hsl(${idx * 60}, 70%, 50%)`}
                        strokeWidth={1}
                        dot={false}
                      />
                    ))}
                  </LineChart>
                </ResponsiveContainer>
              </div>
            )}
            {viewMode === 'spectrogram' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M9 19v-6a2 2 0 00-2-2H5a2 2 0 00-2 2v6a2 2 0 002 2h2a2 2 0 002-2zm0 0V9a2 2 0 012-2h2a2 2 0 012 2v10m-6 0a2 2 0 002 2h2a2 2 0 002-2m0 0V5a2 2 0 012-2h2a2 2 0 012 2v14a2 2 0 01-2 2h-2a2 2 0 01-2-2z" />
                  </svg>
                  <p className="text-lg">Spectrogram View</p>
                  <p className="text-sm mt-1">Time-frequency representation</p>
                </div>
              </div>
            )}
            {viewMode === 'spikes' && (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M13 10V3L4 14h7v7l9-11h-7z" />
                  </svg>
                  <p className="text-lg">Spike Raster View</p>
                  <p className="text-sm mt-1">Sorted unit activity</p>
                </div>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Analysis Panel */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-6">
        <Card>
          <CardHeader>
            <CardTitle>Power Spectral Density</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="h-64">
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={Array.from({ length: 50 }, (_, i) => ({ freq: i * 2, power: Math.random() * 100 * Math.exp(-i * 0.1) }))}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                  <XAxis dataKey="freq" stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <YAxis stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <Tooltip />
                  <Line type="monotone" dataKey="power" stroke="#0ea5e9" strokeWidth={2} dot={false} />
                </LineChart>
              </ResponsiveContainer>
            </div>
            <div className="mt-4 grid grid-cols-5 gap-2 text-sm">
              {['Delta (0.5-4)', 'Theta (4-8)', 'Alpha (8-12)', 'Beta (12-30)', 'Gamma (30-100)'].map((band) => (
                <div key={band} className="p-2 bg-gray-50 dark:bg-gray-800 rounded">
                  <p className="font-medium">{band.split(' ')[0]}</p>
                  <p className="text-primary-600 dark:text-primary-400">{(Math.random() * 50).toFixed(1)} µV²</p>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Spike Sorting Results</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="space-y-3">
              {Array.from({ length: 5 }, (_, i) => (
                <div key={i} className="p-3 bg-gray-50 dark:bg-gray-800 rounded-lg flex items-center justify-between">
                  <div className="flex items-center space-x-3">
                    <div className="w-8 h-8 rounded-full flex items-center justify-center text-white font-medium" style={{ backgroundColor: `hsl(${i * 60}, 70%, 50%)` }}>
                      {i + 1}
                    </div>
                    <div>
                      <p className="font-medium">Unit {i + 1}</p>
                      <p className="text-sm text-gray-500 dark:text-gray-400">{Math.floor(Math.random() * 1000) + 500} spikes • {Math.random() * 20 + 5} Hz</p>
                    </div>
                  </div>
                  <div className="text-right">
                    <p className="text-sm text-gray-500 dark:text-gray-400">ISI Viol: {(Math.random() * 2).toFixed(1)}%</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">SNR: {(Math.random() * 5 + 3).toFixed(1)}</p>
                  </div>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}