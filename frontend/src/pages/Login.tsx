import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useForm } from 'react-hook-form';
import { zodResolver } from '@hookform/resolvers/zod';
import { z } from 'zod';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/Card';
import { api, setStoredToken } from '@/lib/api';

const loginSchema = z.object({
  email: z.string().email('Invalid email address'),
  password: z.string().min(8, 'Password must be at least 8 characters'),
  dataClass: z.string().min(1),
  action: z.string().min(1),
  remember: z.boolean().optional(),
});

type LoginForm = z.infer<typeof loginSchema>;

const DATA_CLASSES = [
  'eeg_raw',
  'ecog_raw',
  'neuropixels_raw',
  'dti_tractography',
  'functional_mri',
  'structural_mri',
];

export function Login() {
  const navigate = useNavigate();
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const {
    register,
    handleSubmit,
    formState: { errors },
  } = useForm<LoginForm>({
    resolver: zodResolver(loginSchema),
    defaultValues: {
      email: 'researcher@lab.edu',
      password: 'password123',
      dataClass: 'eeg_raw',
      action: 'read',
      remember: true,
    },
  });

  const onSubmit = async (values: LoginForm) => {
    setLoading(true);
    setError(null);
    try {
      // Admin-issued capability token flow: the platform mints a short-lived
      // Ed25519-signed capability token scoped to the researcher (subject) and
      // the data class/action they requested. SSO/OAuth is deferred per spec.
      const issued = await api.issueToken({
        subject: values.email,
        resource_class: values.dataClass,
        action: values.action,
        cohort: null,
        subject_id: null,
        expiry_hours: 8,
      });

      // Confirm the token is verifiable before trusting it client-side.
      const verified = await api.verifyToken(issued.token);
      if (!verified.valid) {
        throw new Error('Issued token failed verification');
      }

      setStoredToken(issued.token);
      navigate('/');
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Authentication failed');
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="min-h-screen flex items-center justify-center bg-gray-50 dark:bg-gray-900 px-4">
      <div className="w-full max-w-md">
        {/* Logo */}
        <div className="text-center mb-8">
          <h1 className="text-3xl font-bold text-primary-600 dark:text-primary-400">tpt-cerebrum</h1>
          <p className="text-gray-500 dark:text-gray-400 mt-2">Neuroscience Data Platform</p>
        </div>

        <Card>
          <CardHeader className="text-center">
            <CardTitle>Sign In</CardTitle>
            <p className="text-gray-500 dark:text-gray-400 mt-1">Enter your credentials to access the platform</p>
          </CardHeader>
          <CardContent>
            <form onSubmit={handleSubmit(onSubmit)} className="space-y-4">
              {error && (
                <div className="p-3 bg-red-50 dark:bg-red-900/30 border border-red-200 dark:border-red-800 text-red-700 dark:text-red-300 rounded-lg text-sm">
                  {error}
                </div>
              )}

              <div>
                <label htmlFor="email" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Email
                </label>
                <input
                  id="email"
                  type="email"
                  {...register('email')}
                  className={`w-full px-3 py-2 border rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500 ${
                    errors.email ? 'border-red-500' : 'border-gray-300 dark:border-gray-600'
                  }`}
                  placeholder="researcher@lab.edu"
                  disabled={loading}
                />
                {errors.email && (
                  <p className="mt-1 text-sm text-red-600 dark:text-red-400">{errors.email.message}</p>
                )}
              </div>

              <div>
                <label htmlFor="password" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Password
                </label>
                <input
                  id="password"
                  type="password"
                  {...register('password')}
                  className={`w-full px-3 py-2 border rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500 ${
                    errors.password ? 'border-red-500' : 'border-gray-300 dark:border-gray-600'
                  }`}
                  placeholder="••••••••"
                  disabled={loading}
                />
                {errors.password && (
                  <p className="mt-1 text-sm text-red-600 dark:text-red-400">{errors.password.message}</p>
                )}
              </div>

              <div>
                <label htmlFor="dataClass" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Data Class
                </label>
                <select
                  id="dataClass"
                  {...register('dataClass')}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                >
                  {DATA_CLASSES.map((dc) => (
                    <option key={dc} value={dc}>{dc}</option>
                  ))}
                </select>
              </div>

              <div>
                <label htmlFor="action" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Action
                </label>
                <select
                  id="action"
                  {...register('action')}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                >
                  <option value="read">read</option>
                  <option value="query">query</option>
                  <option value="write">write</option>
                  <option value="export">export</option>
                </select>
              </div>

              <div>
                <label htmlFor="dataClass" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Data Class
                </label>
                <select
                  id="dataClass"
                  {...register('dataClass')}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                >
                  {DATA_CLASSES.map((dc) => (
                    <option key={dc} value={dc}>{dc}</option>
                  ))}
                </select>
              </div>

              <div>
                <label htmlFor="action" className="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                  Action
                </label>
                <select
                  id="action"
                  {...register('action')}
                  className="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-800 text-gray-900 dark:text-white focus:ring-2 focus:ring-primary-500"
                >
                  <option value="read">read</option>
                  <option value="query">query</option>
                  <option value="write">write</option>
                  <option value="export">export</option>
                </select>
              </div>

              <div className="flex items-center justify-between">
                <label className="flex items-center">
                  <input
                    type="checkbox"
                    {...register('remember')}
                    className="w-4 h-4 text-primary-600 border-gray-300 rounded focus:ring-primary-500"
                  />
                  <span className="ml-2 text-sm text-gray-600 dark:text-gray-400">Remember me</span>
                </label>
                <a href="#" className="text-sm text-primary-600 dark:text-primary-400 hover:underline">
                  Forgot password?
                </a>
              </div>

              <button
                type="submit"
                disabled={loading}
                className="w-full py-2.5 px-4 bg-primary-600 text-white rounded-lg font-medium hover:bg-primary-700 disabled:opacity-50 disabled:cursor-not-allowed transition-colors"
              >
                {loading ? 'Signing in...' : 'Sign In'}
              </button>
            </form>

            <div className="mt-6 border-t border-gray-200 dark:border-gray-700 pt-6">
              <p className="text-sm text-gray-500 dark:text-gray-400 text-center mb-4">Capability Token Flow</p>
              <div className="space-y-2 text-sm bg-gray-50 dark:bg-gray-800 p-3 rounded-lg font-mono">
                <p>Subject: researcher@lab.edu</p>
                <p>Grant: read on selected data class</p>
                <p className="text-gray-500">Mints an Ed25519 capability token (bearer)</p>
              </div>
            </div>
          </CardContent>
        </Card>

        <div className="mt-6 text-center text-sm text-gray-500 dark:text-gray-400">
          <p>Version 0.1.0 • <a href="#" className="text-primary-600 dark:text-primary-400 hover:underline">Documentation</a> • <a href="#" className="text-primary-600 dark:text-primary-400 hover:underline">Support</a></p>
        </div>
      </div>
    </div>
  );
}