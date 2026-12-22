import {
  computed,
  Directive,
  effect,
  inject,
  Injectable,
  input,
  signal,
  TemplateRef,
  untracked,
} from '@angular/core';

interface Claim {
  actions: TemplateRef<unknown>;
  close?: () => void;
}

/**
 * Buttons that take the composer's place, e.g. Cancel and Send in comment mode
 * (ADR 0093). The newest claim shows. A claim with `close` ends the earlier ones
 * that have one, so only one answer is in comment mode.
 */
@Injectable({ providedIn: 'root' })
export class FooterActions {
  private readonly claims = signal<Claim[]>([]);
  readonly shown = computed(() => this.claims().at(-1)?.actions);

  claim(actions: TemplateRef<unknown>, close?: () => void) {
    const ended = close ? this.claims().filter((c) => c.close) : [];
    this.claims.update((claims) => [
      ...claims.filter((c) => !ended.includes(c)),
      { actions, close },
    ]);
    for (const c of ended) c.close!();
  }

  release(actions: TemplateRef<unknown>) {
    this.claims.update((claims) => claims.filter((c) => c.actions !== actions));
  }
}

/** Shows its template in the composer's place while it exists; the value is the claim's `close`, if any. */
@Directive({ selector: 'ng-template[appFooterActions]' })
export class FooterActionsTemplate {
  readonly appFooterActions = input<(() => void) | ''>('');

  constructor() {
    const footer = inject(FooterActions);
    const actions = inject<TemplateRef<unknown>>(TemplateRef);
    effect((cleanup) => {
      const close = this.appFooterActions() || undefined;
      untracked(() => footer.claim(actions, close));
      cleanup(() => footer.release(actions));
    });
  }
}
