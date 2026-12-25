import { computed, DestroyRef, inject, Injectable, resource, signal } from '@angular/core';
import { Router } from '@angular/router';
import * as acp from '@agentclientprotocol/sdk';
import { Acp, errorText } from '../acp';
import { valueOf } from '../resource';

/** `_rho/dirs`: the subdirectories of a level. */
export interface Dirs {
  entries: string[];
  /** Canonical, if the path is a directory a session may start in. */
  dir: string | null;
}

/** The folders of the daemon's machine, and starting a session in one. Provide it per component. */
@Injectable()
export class Folders {
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  private readonly destroyRef = inject(DestroyRef);

  private readonly homeDir = resource({
    params: () => this.acp.agent(),
    loader: async ({ params: agent }) => (await listDirs(agent, '~')).dir ?? undefined,
  });
  /** What `~` stands for, undefined until rho answered. */
  readonly home = computed(() => valueOf(this.homeDir));

  private readonly running = signal(false);
  readonly busy = computed(() => this.running() || !this.acp.agent());
  readonly failed = signal<string | undefined>(undefined);

  /** Creates the last level of `path`; resolves with the new folder, undefined if that failed. */
  create(path: string) {
    return this.run(
      async (agent) => (await agent.request<{ dir: string }>('_rho/mkdir', { path })).dir,
    );
  }

  /** Starts a session in `path` and opens it; resolves with its id, undefined if that failed. */
  start(path: string) {
    return this.run(async (agent) => {
      // The canonical path: attaching compares cwds exactly.
      const { dir: cwd } = await listDirs(agent, path);
      if (!cwd) throw new Error(`${path} is no folder under ~ or /tmp`);
      const { sessionId } = await agent.request(acp.methods.agent.session.new, {
        cwd,
        mcpServers: [],
      });
      this.acp.remember({ sessionId, cwd });
      // The user went elsewhere meanwhile.
      if (!this.destroyRef.destroyed) await this.router.navigate(['/session', sessionId]);
      return sessionId;
    });
  }

  private async run<T>(f: (agent: acp.ClientContext) => Promise<T>) {
    const agent = this.acp.agent();
    if (!agent || this.running()) return undefined;
    this.running.set(true);
    this.failed.set(undefined);
    try {
      return await f(agent);
    } catch (e) {
      this.failed.set(errorText(e));
      return undefined;
    } finally {
      this.running.set(false);
    }
  }
}

export function listDirs(agent: acp.ClientContext, path: string) {
  return agent.request<Dirs>('_rho/dirs', { path });
}
