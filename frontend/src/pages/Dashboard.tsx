import { useQuery } from '@tanstack/react-query';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import { LineChart, Line, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer } from 'recharts';

interface SubjectSummary {
  id: string;
  name: string;
  sessions: number;
  lastActivity: string;
  dataClasses: string[];
}

interface MetricData {
  timestamp: string;
  value: number;
}

export function Dashboard() {
  const { data: subjects } = useQuery<SubjectSummary[]>({
    queryKey: ['subjects'],
    queryFn: async () => {
      // Mock data
      return [
        { id: 'sub-001', name: 'Subject 001', sessions: 5, lastActivity: '2024-01-15', dataClasses: ['structural_mri', 'functional_mri', 'dti_tractography'] },
        { id: 'sub-002', name: 'Subject 002', sessions: 3, lastActivity: '2024-01-10', dataClasses: ['eeg_raw', 'neuropixels_raw'] },
        { id: 'sub-003', name: 'Subject 003', sessions: 7, lastActivity: '2024-01-14', dataClasses: ['structural_mri', 'functional_mri', 'scrna_seq'] },
      ];
    },
  });

  const { data: metrics } = useQuery<MetricData[]>({
    queryKey: ['system-metrics'],
    queryFn: async () => {
      // Mock time series data
      return Array.from({ length: 24 }, (_, i) => ({
        timestamp: `${i}:00`,
        value: Math.random() * 100,
      }));
    },
  });

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Dashboard</h1>
        <div className="flex items-center space-x-2 text-sm text-gray-500 dark:text-gray-400">
          <span className="flex items-center">
            <span className="w-2 h-2 rounded-full bg-green-500 mr-2" />
            System Online
          </span>
        </div>
      </div>

      {/* Stats Cards */}
      <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-4 gap-4">
        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">Total Subjects</CardTitle>
            <svg className="h-4 w-4 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M17 20h5v-2a3 3 0 00-5.356-1.857M17 20H7m10 0v-2c0-.656-.126-1.283-.356-1.857M7 20H2v-2a3 3 0 015.356-1.857M7 20v-2c0-.656.126-1.283.356-1.857m0 0a5.002 5.002 0 019.288 0M15 7a3 3 0 11-6 0 3 3 0 016 0zm6 3a2 2 0 11-4 0 2 2 0 014 0zM7 10a2 2 0 11-4 0 2 2 0 014 0z" />
            </svg>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">{subjects?.length || 0}</div>
            <p className="text-xs text-gray-500 dark:text-gray-400">Active research subjects</p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">Total Sessions</CardTitle>
            <svg className="h-4 w-4 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 7V3m8 4V3m-9 8h10M5 21h14a2 2 0 002-2V7a2 2 0 00-2-2H5a2 2 0 00-2 2v12a2 2 0 002 2z" />
            </svg>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">{subjects?.reduce((sum, s) => sum + s.sessions, 0) || 0}</div>
            <p className="text-xs text-gray-500 dark:text-gray-400">Recording sessions</p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">Data Classes</CardTitle>
            <svg className="h-4 w-4 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 7v10c0 2.21 3.582 4 8 4s8-1.79 8-4V7M4 7c0 2.21 3.582 4 8 4s8-1.79 8-4M4 7c0-2.21 3.582-4 8-4s8 1.79 8 4" />
            </svg>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">
              {new Set(subjects?.flatMap(s => s.dataClasses) || []).size}
            </div>
            <p className="text-xs text-gray-500 dark:text-gray-400">Unique data modalities</p>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="flex flex-row items-center justify-between space-y-0 pb-2">
            <CardTitle className="text-sm font-medium">Storage Used</CardTitle>
            <svg className="h-4 w-4 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M3 16.5v2.25A2.25 2.25 0 005.25 21h13.5A2.25 2.25 0 0021 18.75V16.5m-13.5-9L12 3m0 0l4.5 4.5M12 3v13.5" />
            </svg>
          </CardHeader>
          <CardContent>
            <div className="text-2xl font-bold">2.4 TB</div>
            <p className="text-xs text-gray-500 dark:text-gray-400">Of 10 TB available</p>
          </CardContent>
        </Card>
      </div>

      {/* Recent Subjects & System Metrics */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-6">
        <Card>
          <CardHeader>
            <CardTitle>Recent Subjects</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="space-y-4">
              {subjects?.map((subject) => (
                <div key={subject.id} className="flex items-center justify-between p-3 bg-gray-50 dark:bg-gray-800 rounded-lg">
                  <div>
                    <p className="font-medium">{subject.name}</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">
                      {subject.sessions} sessions • Last: {subject.lastActivity}
                    </p>
                  </div>
                  <div className="flex items-center space-x-1">
                    {subject.dataClasses.map((dc) => (
                      <span key={dc} className="px-2 py-0.5 text-xs bg-primary-100 dark:bg-primary-900 text-primary-700 dark:text-primary-300 rounded">
                        {dc}
                      </span>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>System Throughput (24h)</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="h-64">
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={metrics || []}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
                  <XAxis dataKey="timestamp" stroke="#9ca3af" tick={{ fontSize: 12 }} />
                  <YAxis stroke="#9ca3af" tick={{ fontSize: 12 }} />
                  <Tooltip />
                  <Line
                    type="monotone"
                    dataKey="value"
                    stroke="#0ea5e9"
                    strokeWidth={2}
                    dot={false}
                    activeDot={{ r: 6 }}
                  />
                </LineChart>
              </ResponsiveContainer>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* Quick Actions */}
      <Card>
        <CardHeader>
          <CardTitle>Quick Actions</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            <a href="/connectome" className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-800 transition-colors">
              <h3 className="font-medium">View Connectome</h3>
              <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">Explore structural & functional connectivity</p>
            </a>
            <a href="/electrophysiology" className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-800 transition-colors">
              <h3 className="font-medium">Electrophysiology</h3>
              <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">Analyze neural recordings & spike sorting</p>
            </a>
            <a href="/spatial" className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-800 transition-colors">
              <h3 className="font-medium">Spatial Transcriptomics</h3>
              <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">Visualize gene expression in tissue</p>
            </a>
            <a href="/simulation" className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-800 transition-colors">
              <h3 className="font-medium">Run Simulation</h3>
              <p className="text-sm text-gray-500 dark:text-gray-400 mt-1">Configure biophysical models</p>
            </a>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}