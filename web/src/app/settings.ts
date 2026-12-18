import { Injectable, signal } from '@angular/core';
import { mock } from './dev/mock';

export interface Server {
  url: string;
  token: string;
}

const KEY = 'rho.server';

/** The daemon to talk to, kept in localStorage. */
@Injectable({ providedIn: 'root' })
export class Settings {
  readonly server = signal<Server | undefined>(load());

  save(server: Server) {
    localStorage.setItem(KEY, JSON.stringify(server));
    this.server.set(server);
  }
}

function load(): Server | undefined {
  // `?mock` connects the development build to its in-memory rho (ADR 0093).
  if (mock && new URLSearchParams(location.search).has('mock')) {
    const server = { url: mock.url, token: 'mock' };
    localStorage.setItem(KEY, JSON.stringify(server));
    return server;
  }
  try {
    const raw = localStorage.getItem(KEY);
    return raw ? (JSON.parse(raw) as Server) : undefined;
  } catch {
    return undefined;
  }
}
