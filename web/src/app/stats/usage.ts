import type { Latest } from './charts';

/** A month's sums. */
export interface Totals {
  cost: number;
  requests: number;
  sessions: number;
  activeHours: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
}

export interface WindowStats {
  peak: number;
  highMs: number;
  hourly: (number | null)[];
  latest: Latest;
}

export interface ProviderStats {
  provider: string;
  cost: number;
  requests: number;
  days: number[];
  fiveHour: WindowStats | null;
  sevenDay: WindowStats | null;
}

export interface ModelStats {
  provider: string;
  model: string;
  requests: number;
  cost: number;
  outputTokens: number;
}

export interface ProjectStats {
  /** Null for API proxy requests and deleted sessions. */
  path: string | null;
  requests: number;
  cost: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  inputCost: number;
  outputCost: number;
  cacheReadCost: number;
  cacheWriteCost: number;
}

/** `_rho/stats`: a month's usage, see rho/src/store/stats.rs. */
export interface StatsResponse {
  totals: Totals;
  previous: Totals;
  providers: ProviderStats[];
  models: ModelStats[];
  /** Cost per hour from the first day on. */
  hourly: number[];
  projects: ProjectStats[];
  first: number | null;
}
