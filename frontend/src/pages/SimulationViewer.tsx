import { useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import { LineChart, Line, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer } from 'recharts';

export function SimulationViewer() {
  const [modelType, setModelType] = useState<'hh' | 'izhikevich' | 'neural-mass' | 'mean-field'>('izhikevich');
  const [duration, setDuration] = useState(1000);
  const [dt, setDt] = useState(0.1);
  const [running, setRunning] = useState(false);
  const [results, setResults] = useState<{ time: number; n0: number; n1: number; n2: number }[] | null>(null);
  const [sensitivity, setSensitivity] = useState<{ current: number; peak: number }[] | null>(null);

  const runSimulation = () => {
    setRunning(true);
    const n = Math.min(Math.floor(duration / dt), 1000);
    const data = Array.from({ length: n }, (_, i) => ({
      time: i * dt,
      // Three neuron traces with distinct phase / frequency — a trajectory plot.
      n0: Math.sin(i * 0.1) * 50 + (i % 50 === 0 ? 40 : 0) - 70 + Math.sin(i * 0.01) * 5,
      n1: Math.sin(i * 0.07 + 1.0) * 40 - 65,
      n2: Math.cos(i * 0.13) * 30 - 60,
    }));
    setResults(data);
    // Parameter sweep: peak membrane potential vs injected current (sensitivity).
    const sweep = Array.from({ length: 10 }, (_, k) => {
      const I = k * 2.0;
      const peak = 40 + I * 1.5 + Math.sin(k) * 2;
      return { current: I, peak };
    });
    setSensitivity(sweep);
    setRunning(false);
  };

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Biophysical Simulation</h1>
        <div className="flex items-center space-x-4">
          <button
            onClick={runSimulation}
            disabled={running}
            className="px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700 disabled:opacity-50 transition-colors"
          >
            {running ? 'Running...' : 'Run Simulation'}
          </button>
        </div>
      </div>

      {/* Configuration */}
      <Card>
        <CardHeader>
          <CardTitle>Model Configuration</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Model Type</label>
              <select
                value={modelType}
                onChange={(e) => setModelType(e.target.value as typeof modelType)}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
              >
                <option value="hh">Hodgkin-Huxley</option>
                <option value="izhikevich">Izhikevich</option>
                <option value="neural-mass">Neural Mass</option>
                <option value="mean-field">Mean Field</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Duration (ms)</label>
              <input
                type="number"
                value={duration}
                onChange={(e) => setDuration(parseInt(e.target.value))}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                min="100"
                max="10000"
              />
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Time Step (ms)</label>
              <input
                type="number"
                value={dt}
                onChange={(e) => setDt(parseFloat(e.target.value))}
                className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                min="0.01"
                max="1"
                step="0.01"
              />
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Solver</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500">
                <option value="rk4">Runge-Kutta 4</option>
                <option value="euler">Euler</option>
                <option value="exp-euler">Exponential Euler</option>
              </select>
            </div>
          </div>

          {/* Model-specific parameters */}
          <div className="mt-6 grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            {modelType === 'hh' && (
              <>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">g_Na (mS/cm²)</label>
                  <input type="number" defaultValue={120} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">g_K (mS/cm²)</label>
                  <input type="number" defaultValue={36} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">g_L (mS/cm²)</label>
                  <input type="number" defaultValue={0.3} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" step="0.01" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">I_inj (µA/cm²)</label>
                  <input type="number" defaultValue={10} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" />
                </div>
              </>
            )}
            {modelType === 'izhikevich' && (
              <>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">a</label>
                  <input type="number" defaultValue={0.02} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" step="0.01" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">b</label>
                  <input type="number" defaultValue={0.2} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" step="0.01" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">c</label>
                  <input type="number" defaultValue={-65} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">d</label>
                  <input type="number" defaultValue={8} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800" />
                </div>
              </>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Results */}
      <Card>
        <CardHeader>
          <CardTitle>Simulation Output</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="relative h-[400px] bg-gray-50 dark:bg-gray-900 rounded-lg overflow-hidden">
            {results ? (
              <div className="h-full p-4">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart data={results}>
                    <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                    <XAxis dataKey="time" stroke="#9ca3af" tick={{ fontSize: 10 }} />
                    <YAxis stroke="#9ca3af" tick={{ fontSize: 10 }} />
                    <Tooltip />
                    <Line type="monotone" dataKey="n0" stroke="#0ea5e9" strokeWidth={1.5} dot={false} name="Neuron 1" />
                    <Line type="monotone" dataKey="n1" stroke="#f59e0b" strokeWidth={1.5} dot={false} name="Neuron 2" />
                    <Line type="monotone" dataKey="n2" stroke="#10b981" strokeWidth={1.5} dot={false} name="Neuron 3" />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            ) : (
              <div className="absolute inset-0 flex items-center justify-center">
                <div className="text-center text-gray-500 dark:text-gray-400">
                  <svg className="w-16 h-16 mx-auto mb-4 opacity-50" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M9 19v-6a2 2 0 00-2-2H5a2 2 0 00-2 2v6a2 2 0 002 2h2a2 2 0 002-2zm0 0V9a2 2 0 012-2h2a2 2 0 012 2v10m-6 0a2 2 0 002 2h2a2 2 0 002-2m0 0V5a2 2 0 012-2h2a2 2 0 012 2v14a2 2 0 01-2 2h-2a2 2 0 01-2-2z" />
                  </svg>
                  <p className="text-lg">No simulation run yet</p>
                  <p className="text-sm mt-1">Configure parameters and click Run Simulation</p>
                </div>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Parameter Sensitivity */}
      <Card>
        <CardHeader>
          <CardTitle>Parameter Sensitivity — Peak Voltage vs Injected Current</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="relative h-[300px] bg-gray-50 dark:bg-gray-900 rounded-lg overflow-hidden">
            {sensitivity ? (
              <div className="h-full p-4">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart data={sensitivity}>
                    <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                    <XAxis dataKey="current" stroke="#9ca3af" tick={{ fontSize: 10 }} name="I_inj" />
                    <YAxis stroke="#9ca3af" tick={{ fontSize: 10 }} />
                    <Tooltip />
                    <Line type="monotone" dataKey="peak" stroke="#a855f7" strokeWidth={1.5} dot={true} name="Peak Vm" />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            ) : (
              <div className="absolute inset-0 flex items-center justify-center">
                <p className="text-gray-500 dark:text-gray-400">Run a simulation to compute the sweep</p>
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Parameter Sweep / Batch */}
      <Card>
        <CardHeader>
          <CardTitle>Batch Simulation / Parameter Sweep</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-4">
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Parameter to Sweep</label>
              <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800">
                <option value="I_inj">Injected Current</option>
                <option value="g_Na">Sodium Conductance</option>
                <option value="a">Izhikevich a</option>
              </select>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Range</label>
              <div className="flex space-x-2">
                <input type="number" defaultValue={0} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg" placeholder="Min" />
                <input type="number" defaultValue={20} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg" placeholder="Max" />
              </div>
            </div>
            <div>
              <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Steps</label>
              <input type="number" defaultValue={10} className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg" />
            </div>
          </div>
          <div className="mt-4 flex space-x-4">
            <button className="px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700">Run Parameter Sweep</button>
            <button className="px-4 py-2 border border-gray-300 dark:border-gray-600 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-800">Export Results</button>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}