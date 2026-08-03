import { useState } from 'react';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';

export function Settings() {
  const [activeTab, setActiveTab] = useState<'general' | 'api' | 'storage' | 'users'>('general');

  return (
    <div className="space-y-6">
      <h1 className="text-2xl font-bold text-gray-900 dark:text-white">Settings</h1>

      {/* Tab Navigation */}
      <div className="border-b border-gray-200 dark:border-gray-700">
        <nav className="flex space-x-8" aria-label="Settings tabs">
          {(['general', 'api', 'storage', 'users'] as const).map((tab) => (
            <button
              key={tab}
              onClick={() => setActiveTab(tab)}
              className={`py-4 px-1 border-b-2 font-medium text-sm transition-colors ${
                activeTab === tab
                  ? 'border-primary-500 text-primary-600 dark:text-primary-400'
                  : 'border-transparent text-gray-500 hover:text-gray-700 dark:text-gray-400 dark:hover:text-gray-200'
              }`}
            >
              {tab.charAt(0).toUpperCase() + tab.slice(1)}
            </button>
          ))}
        </nav>
      </div>

      {/* General Settings */}
      {activeTab === 'general' && (
        <Card>
          <CardHeader>
            <CardTitle>General Settings</CardTitle>
          </CardHeader>
          <CardContent className="space-y-6">
            <div>
              <h3 className="text-lg font-medium mb-4">Application</h3>
              <div className="space-y-4">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="font-medium">Dark Mode</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">Use system preference or toggle manually</p>
                  </div>
                  <button className="relative inline-flex h-6 w-11 items-center rounded-full bg-gray-300 dark:bg-gray-600 transition-colors">
                    <span className="inline-block h-4 w-4 transform bg-white rounded-full transition-transform" />
                  </button>
                </div>
                <div className="flex items-center justify-between">
                  <div>
                    <p className="font-medium">Auto-save</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">Automatically save changes</p>
                  </div>
                  <button className="relative inline-flex h-6 w-11 items-center rounded-full bg-primary-600 transition-colors">
                    <span className="inline-block h-4 w-4 transform bg-white rounded-full translate-x-6 transition-transform" />
                  </button>
                </div>
                <div className="flex items-center justify-between">
                  <div>
                    <p className="font-medium">Notifications</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">Receive browser notifications</p>
                  </div>
                  <button className="relative inline-flex h-6 w-11 items-center rounded-full bg-gray-300 dark:bg-gray-600 transition-colors">
                    <span className="inline-block h-4 w-4 transform bg-white rounded-full transition-transform" />
                  </button>
                </div>
              </div>
            </div>

            <div className="border-t border-gray-200 dark:border-gray-700 pt-6">
              <h3 className="text-lg font-medium mb-4">Data & Privacy</h3>
              <div className="space-y-4">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="font-medium">Analytics</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">Help improve the platform with anonymous usage data</p>
                  </div>
                  <button className="relative inline-flex h-6 w-11 items-center rounded-full bg-primary-600 transition-colors">
                    <span className="inline-block h-4 w-4 transform bg-white rounded-full translate-x-6 transition-transform" />
                  </button>
                </div>
                <div className="flex items-center justify-between">
                  <div>
                    <p className="font-medium">Crash Reporting</p>
                    <p className="text-sm text-gray-500 dark:text-gray-400">Automatically send crash reports</p>
                  </div>
                  <button className="relative inline-flex h-6 w-11 items-center rounded-full bg-primary-600 transition-colors">
                    <span className="inline-block h-4 w-4 transform bg-white rounded-full translate-x-6 transition-transform" />
                  </button>
                </div>
              </div>
            </div>
          </CardContent>
        </Card>
      )}

      {/* API Settings */}
      {activeTab === 'api' && (
        <Card>
          <CardHeader>
            <CardTitle>API Configuration</CardTitle>
          </CardHeader>
          <CardContent className="space-y-6">
            <div>
              <h3 className="text-lg font-medium mb-4">Backend Connection</h3>
              <div className="space-y-4">
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">API Base URL</label>
                  <input
                    type="text"
                    defaultValue="http://localhost:8080"
                    className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white"
                  />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">WebSocket URL</label>
                  <input
                    type="text"
                    defaultValue="ws://localhost:8080/ws"
                    className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white"
                  />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Request Timeout (ms)</label>
                  <input
                    type="number"
                    defaultValue={30000}
                    className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white"
                  />
                </div>
              </div>
            </div>

            <div className="border-t border-gray-200 dark:border-gray-700 pt-6">
              <h3 className="text-lg font-medium mb-4">Authentication</h3>
              <div className="space-y-4">
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Auth Provider</label>
                  <select className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800">
                    <option>OAuth2 / OIDC</option>
                    <option>API Key</option>
                    <option>JWT</option>
                  </select>
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Client ID</label>
                  <input
                    type="text"
                    placeholder="your-client-id"
                    className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800"
                  />
                </div>
                <div>
                  <label className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Token Refresh Interval (min)</label>
                  <input
                    type="number"
                    defaultValue={55}
                    className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800"
                  />
                </div>
              </div>
            </div>

            <div className="flex justify-end">
              <button className="px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700">Save API Settings</button>
            </div>
          </CardContent>
        </Card>
      )}

      {/* Storage Settings */}
      {activeTab === 'storage' && (
        <Card>
          <CardHeader>
            <CardTitle>Storage Configuration</CardTitle>
          </CardHeader>
          <CardContent className="space-y-6">
            <div>
              <h3 className="text-lg font-medium mb-4">Storage Backends</h3>
              <div className="space-y-4">
                {[
                  { name: 'Primary (S3)', type: 'S3', bucket: 'tpt-cerebrum-primary', region: 'us-east-1', status: 'connected' },
                  { name: 'Archive (Glacier)', type: 'S3 Glacier', bucket: 'tpt-cerebrum-archive', region: 'us-east-1', status: 'connected' },
                  { name: 'Cache (Redis)', type: 'Redis', bucket: 'localhost:6379', region: '', status: 'connected' },
                ].map((backend) => (
                  <div key={backend.name} className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg flex items-center justify-between">
                    <div className="flex items-center space-x-4">
                      <div className="w-10 h-10 rounded-lg bg-primary-100 dark:bg-primary-900 flex items-center justify-center">
                        <svg className="w-5 h-5 text-primary-600 dark:text-primary-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M3 16.5v2.25A2.25 2.25 0 005.25 21h13.5A2.25 2.25 0 0021 18.75V16.5m-13.5-9L12 3m0 0l4.5 4.5M12 3v13.5" />
                        </svg>
                      </div>
                      <div>
                        <p className="font-medium">{backend.name}</p>
                        <p className="text-sm text-gray-500 dark:text-gray-400">{backend.type} • {backend.bucket} {backend.region && `• ${backend.region}`}</p>
                      </div>
                    </div>
                    <span className={`px-2 py-1 text-xs rounded-full ${backend.status === 'connected' ? 'bg-green-100 text-green-800 dark:bg-green-900 dark:text-green-300' : 'bg-red-100 text-red-800 dark:bg-red-900 dark:text-red-300'}`}>
                      {backend.status}
                    </span>
                  </div>
                ))}
              </div>
            </div>

            <div className="border-t border-gray-200 dark:border-gray-700 pt-6">
              <h3 className="text-lg font-medium mb-4">Retention Policies</h3>
              <div className="space-y-4">
                {[
                  { class: 'Raw Data', retention: '7 years', action: 'Archive to Glacier' },
                  { class: 'Processed Data', retention: '3 years', action: 'Compress & Archive' },
                  { class: 'Derived Results', retention: '1 year', action: 'Delete' },
                  { class: 'Simulation Output', retention: '90 days', action: 'Delete' },
                ].map((policy) => (
                  <div key={policy.class} className="p-4 border border-gray-200 dark:border-gray-700 rounded-lg flex items-center justify-between">
                    <div>
                      <p className="font-medium">{policy.class}</p>
                      <p className="text-sm text-gray-500 dark:text-gray-400">Retain for {policy.retention} then {policy.action.toLowerCase()}</p>
                    </div>
                    <button className="px-3 py-1 text-sm border border-gray-300 dark:border-gray-600 rounded hover:bg-gray-50 dark:hover:bg-gray-800">Edit</button>
                  </div>
                ))}
              </div>
            </div>
          </CardContent>
        </Card>
      )}

      {/* Users Settings */}
      {activeTab === 'users' && (
        <Card>
          <CardHeader>
            <CardTitle>User Management</CardTitle>
          </CardHeader>
          <CardContent>
            <div className="flex items-center justify-between mb-6">
              <h3 className="text-lg font-medium">Team Members</h3>
              <button className="px-4 py-2 bg-primary-600 text-white rounded-lg hover:bg-primary-700">Invite User</button>
            </div>
            <div className="overflow-x-auto">
              <table className="w-full">
                <thead>
                  <tr className="border-b border-gray-200 dark:border-gray-700">
                    <th className="text-left p-3 font-medium text-gray-500 dark:text-gray-400">Name</th>
                    <th className="text-left p-3 font-medium text-gray-500 dark:text-gray-400">Email</th>
                    <th className="text-left p-3 font-medium text-gray-500 dark:text-gray-400">Role</th>
                    <th className="text-left p-3 font-medium text-gray-500 dark:text-gray-400">Status</th>
                    <th className="text-left p-3 font-medium text-gray-500 dark:text-gray-400">Last Active</th>
                    <th className="text-right p-3 font-medium text-gray-500 dark:text-gray-400">Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {[
                    { name: 'Dr. Sarah Chen', email: 'sarah.chen@lab.edu', role: 'Admin', status: 'active', lastActive: '2 min ago' },
                    { name: 'Prof. Michael Torres', email: 'm.torres@university.edu', role: 'Researcher', status: 'active', lastActive: '1 hour ago' },
                    { name: 'Alex Rivera', email: 'alex.rivera@institute.org', role: 'Analyst', status: 'active', lastActive: '3 days ago' },
                    { name: 'Dr. Priya Patel', email: 'priya.patel@hospital.org', role: 'Clinician', status: 'invited', lastActive: 'Never' },
                  ].map((user, i) => (
                    <tr key={i} className="border-b border-gray-100 dark:border-gray-800">
                      <td className="p-3 font-medium">{user.name}</td>
                      <td className="p-3 text-gray-600 dark:text-gray-300">{user.email}</td>
                      <td className="p-3">
                        <span className="px-2 py-1 text-xs bg-primary-100 dark:bg-primary-900 text-primary-700 dark:text-primary-300 rounded">{user.role}</span>
                      </td>
                      <td className="p-3">
                        <span className={`px-2 py-1 text-xs rounded-full ${user.status === 'active' ? 'bg-green-100 text-green-800 dark:bg-green-900 dark:text-green-300' : 'bg-yellow-100 text-yellow-800 dark:bg-yellow-900 dark:text-yellow-300'}`}>
                          {user.status}
                        </span>
                      </td>
                      <td className="p-3 text-gray-500 dark:text-gray-400">{user.lastActive}</td>
                      <td className="p-3 text-right">
                        <button className="text-primary-600 dark:text-primary-400 hover:underline mr-3">Edit</button>
                        <button className="text-red-600 dark:text-red-400 hover:underline">Remove</button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </CardContent>
        </Card>
      )}
    </div>
  );
}