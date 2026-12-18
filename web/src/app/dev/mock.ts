import type { Stream } from '@agentclientprotocol/sdk';

/** An in-memory rho to connect to instead of a daemon. */
export interface Mock {
  /** The server url that connects to it. */
  url: string;
  connect(): Stream;
}

/**
 * None in production: the `development` build replaces this file with
 * `mock.dev.ts` (ADR 0093).
 */
export const mock: Mock | undefined = undefined;
