import axios from 'axios';

export const API_BASE = import.meta.env.VITE_API_URL ?? '/api';

const TOKEN_KEY = 'cerebrum_capability_token';

export interface IssueTokenRequest {
  subject: string;
  resource_class: string;
  action: string;
  cohort?: string | null;
  subject_id?: string | null;
  expiry_hours: number;
}

export interface IssueTokenResponse {
  token: string;
  expires_at: string;
}

export interface VerifyTokenResponse {
  valid: boolean;
  subject: string;
  resource_class: string;
  action: string;
  expires_at: string;
}

export interface GraphMetric {
  name: string;
  value: number;
}

export interface GraphMetricsResponse {
  subject_id: string;
  small_worldness: number;
  modularity: number;
  rich_club_coefficient: number;
  global_efficiency: number;
}

export interface ChannelMetadata {
  id: string;
  name: string;
  unit: string;
  sample_rate: number;
  channel_type: string;
}

export interface QueryResult {
  channel_ids: string[];
  timestamps: number[];
  values: number[];
}

export interface AuditIntegrityResponse {
  valid: boolean;
}

function getStoredToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function setStoredToken(token: string): void {
  localStorage.setItem(TOKEN_KEY, token);
}

export function clearStoredToken(): void {
  localStorage.removeItem(TOKEN_KEY);
}

export function hasToken(): boolean {
  return getStoredToken() !== null;
}

const client = axios.create({
  baseURL: API_BASE,
});

client.interceptors.request.use((config) => {
  const token = getStoredToken();
  if (token) {
    config.headers = config.headers ?? {};
    config.headers.Authorization = `Bearer ${token}`;
  }
  return config;
});

export const api = {
  client,

  async issueToken(req: IssueTokenRequest): Promise<IssueTokenResponse> {
    const { data } = await client.post<IssueTokenResponse>('/auth/issue', req);
    return data;
  },

  async verifyToken(token: string): Promise<VerifyTokenResponse> {
    const { data } = await client.post<VerifyTokenResponse>('/auth/verify', { token });
    return data;
  },

  async getGraphMetrics(subjectId: string): Promise<GraphMetricsResponse> {
    const { data } = await client.get<GraphMetricsResponse>(`/connectome/metrics/${subjectId}`);
    return data;
  },

  async listChannels(): Promise<ChannelMetadata[]> {
    const { data } = await client.get<ChannelMetadata[]>('/tsdb/channels');
    return data;
  },

  async queryTimeSeries(payload: {
    subject_id: string;
    session_id: string;
    channel_ids: string[];
    start_time: string;
    end_time: string;
  }): Promise<QueryResult> {
    const { data } = await client.post<QueryResult>('/tsdb/query', payload);
    return data;
  },

  async checkAuditIntegrity(): Promise<AuditIntegrityResponse> {
    const { data } = await client.get<AuditIntegrityResponse>('/audit/integrity');
    return data;
  },
};
