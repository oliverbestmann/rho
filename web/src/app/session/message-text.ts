import { Component, computed, inject, input } from '@angular/core';
import { Router } from '@angular/router';
import { Acp } from '../acp';
import { HighlightCode } from '../highlight';
import { linkSessions, MarkdownPipe, SESSION_LINK, shortUploads } from '../markdown';

/** A message's markdown, with `@<session id>` mentions as links named by the session title. */
@Component({
  selector: 'app-message-text',
  imports: [HighlightCode, MarkdownPipe],
  template: `
    @let html = linked() | markdown;
    <div class="markdown" [innerHTML]="html" [appHighlight]="html" (click)="follow($event)"></div>
  `,
  styles: `
    :host {
      display: block;
    }
    :host([hidden]) {
      display: none;
    }
  `,
})
export class MessageText {
  readonly text = input.required<string>();
  private readonly acp = inject(Acp);
  private readonly router = inject(Router);
  protected readonly linked = computed(() =>
    linkSessions(shortUploads(this.text()), (id) => this.acp.title(id)),
  );

  /** Session links open in the app, not in a new tab; a tap on a diagram shows it full screen. */
  protected follow(e: MouseEvent) {
    const target = e.target as Element;
    if (!target.closest('button')) target.closest('.diagram')?.querySelector('button')?.click();
    const href = target.closest('a')?.getAttribute('href');
    if (!href?.startsWith(SESSION_LINK)) return;
    e.preventDefault();
    void this.router.navigateByUrl(href);
  }
}
