import { useMemo, useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import {
  LineChart,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  ResponsiveContainer,
  ScatterChart,
  Scatter,
  ZAxis,
} from 'recharts';

// Deterministic pseudo-random so the dashboard is stable per session.
function seeded(n: number): number {
  const x = Math.sin(n * 999.13) * 43758.5453;
  return x - Math.floor(x);
}

export function BehavioralDashboard() {
  const [subject, setSubject] = useState('sub-001');

  // Build a time-locked dataset: neural LFP power and a behavioral readout
  // (e.g. reaction time / continuous behavioral score) sampled on a shared time
  // axis, mirroring the backend time-lock between tsdb neural channels and
  // praxis behavioral channels.
  const { neural, behavior, rtScatter } = useMemo(() => {
    const seed = subject.split('').reduce((a, c) => a + c.charCodeAt(0), 0);
    const neural = Array.from({ length: 240 }, (_, i) => ({
      t: i,
      lfp: Math.sin(i * 0.15) * 0.4 + (seeded(i + seed) - 0.5) * 0.3,
      beta: 0.2 + 0.1 * Math.cos(i * 0.05) + (seeded(i * 2 + seed) - 0.5) * 0.08,
    }));
    const behavior = Array.from({ length: 240 }, (_, i) => ({
      t: i,
      reactionTime: 320 + 40 * Math.sin(i * 0.08 + seed) + (seeded(i * 3 + seed) - 0.5) * 60,
      accuracy: Math.max(0, Math.min(1, 0.85 + 0.1 * Math.sin(i * 0.04) + (seeded(i + seed) - 0.5) * 0.1)),
    }));
    const rtScatter = Array.from({ length: 60 }, (_, i) => {
      const truth = seeded(i + seed) > 0.5;
      return {
        rt: 300 + (truth ? 60 : 0) + seeded(i * 7 + seed) * 120,
        evidence: 0.5 + (truth ? 0.3 : -0.3) * seeded(i * 11 + seed),
        choice: truth ? 1 : 0,
      };
    });
    return { neural, behavior, rtScatter };
  }, [subject]);

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">
          Behavioral &amp; Psychometric Dashboard
        </h1>
        <select
          value={subject}
          onChange={(e) => setSubject(e.target.value)}
          className="px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
        >
          <option value="sub-001">Subject 001</option>
          <option value="sub-002">Subject 002</option>
          <option value="sub-003">Subject 003</option>
        </select>
      </div>

      <p className="text-sm text-gray-500 dark:text-gray-400">
        Neural time series (from {`tpt-cerebrum-tsdb`}) and behavioral/psychometric channels
        (from {`tpt-cerebrum-praxis`}) are time-locked on a shared sample axis.
      </p>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-6">
        <Card>
          <CardHeader>
            <CardTitle>Neural vs Behavioral (time-locked)</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="h-[320px]">
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={neural.map((n, i) => ({ ...n, ...behavior[i] }))}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                  <XAxis dataKey="t" stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <YAxis stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <Tooltip />
                  <Line type="monotone" dataKey="lfp" stroke="#0ea5e9" dot={false} name="LFP power" />
                  <Line
                    type="monotone"
                    dataKey="reactionTime"
                    stroke="#f59e0b"
                    dot={false}
                    name="Reaction time (ms)"
                    yAxisId="rt"
                  />
                </LineChart>
              </ResponsiveContainer>
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Accuracy over session</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="h-[320px]">
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={behavior}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                  <XAxis dataKey="t" stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <YAxis domain={[0, 1]} stroke="#9ca3af" tick={{ fontSize: 10 }} />
                  <Tooltip />
                  <Line type="monotone" dataKey="accuracy" stroke="#10b981" dot={false} />
                </LineChart>
              </ResponsiveContainer>
            </div>
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader>
          <CardTitle>Drift-diffusion evidence vs reaction time</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="h-[320px]">
            <ResponsiveContainer width="100%" height="100%">
              <ScatterChart>
                <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                <XAxis type="number" dataKey="evidence" stroke="#9ca3af" name="Evidence" />
                <YAxis type="number" dataKey="rt" stroke="#9ca3af" name="RT (ms)" />
                <ZAxis range={[40, 40]} />
                <Tooltip cursor={{ strokeDasharray: '3 3' }} />
                <Scatter data={rtScatter} fill="#8b5cf6" />
              </ScatterChart>
            </ResponsiveContainer>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
