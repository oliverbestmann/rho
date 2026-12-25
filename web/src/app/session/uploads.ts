import { Injectable, signal, WritableSignal } from '@angular/core';
import type { Upload } from './composer';

/** The files attached to each session's draft, kept until sent or a reload of the page. */
@Injectable({ providedIn: 'root' })
export class Uploads {
  private readonly sessions = new Map<string, WritableSignal<Upload[]>>();

  of(sessionId: string) {
    let files = this.sessions.get(sessionId);
    if (!files) this.sessions.set(sessionId, (files = signal<Upload[]>([])));
    return files;
  }
}
