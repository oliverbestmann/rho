import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { MAT_BOTTOM_SHEET_DATA, MatBottomSheetRef } from '@angular/material/bottom-sheet';
import { SelectOption } from './options';
import { SettingsSheet } from './settings-sheet';

const model: SelectOption = {
  id: 'model',
  name: 'Model',
  type: 'select',
  category: 'model',
  currentValue: 'private/opus',
  options: [
    {
      value: 'private/opus',
      name: 'Claude Opus (private)',
      description: 'private/opus, 1M context, $15/$75 per MTok',
    },
    {
      value: 'private/sonnet',
      name: 'Claude Sonnet (private)',
      description: 'private/sonnet, 1M context, $3/$15 per MTok',
    },
    {
      value: 'work/opus',
      name: 'Claude Opus (work)',
      description: 'work/opus, 1M context, $15/$75 per MTok',
    },
    {
      value: 'github-copilot/opus',
      name: 'Claude Opus (github-copilot)',
      description: 'github-copilot/opus, 1M context',
    },
    {
      value: 'github-copilot/gemini',
      name: 'Gemini 4 (github-copilot)',
      description: 'github-copilot/gemini, 1M context',
    },
    {
      value: 'github-copilot/gpt',
      name: 'GPT-6 (github-copilot)',
      description: 'github-copilot/gpt, 400k context',
    },
    {
      value: 'github-copilot/mini',
      name: 'GPT-6 mini (github-copilot)',
      description: 'github-copilot/mini, 400k context',
    },
    {
      value: 'github-copilot/qwen',
      name: 'Qwen 4 (github-copilot)',
      description: 'github-copilot/qwen, 128k context',
    },
  ],
};
const profile: SelectOption = {
  id: 'mode',
  name: 'Profile',
  type: 'select',
  category: 'mode',
  currentValue: 'write',
  options: [{ value: 'write', name: 'Write', description: 'Read and change files' }],
};

describe('SettingsSheet', () => {
  beforeEach(() => localStorage.clear());

  it('switches account tabs without changing the session, collapses >4 models, and keeps recent picks', async () => {
    const set = vi.fn();
    const picked = signal<Record<string, string>>({});
    TestBed.configureTestingModule({
      providers: [
        {
          provide: MAT_BOTTOM_SHEET_DATA,
          useValue: {
            title: signal('T'),
            cwd: signal('/p/rho'),
            project: signal('rho'),
            options: signal([profile, model]),
            picked,
            set,
          },
        },
      ],
    });
    const fixture = TestBed.createComponent(SettingsSheet);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect([...el.querySelectorAll('h3')].map((h) => h.textContent!.trim())).toEqual([
      'Model',
      'Profile',
    ]);

    const tabs = () => [...el.querySelectorAll<HTMLButtonElement>('app-model-picker .account')];
    const rows = () =>
      [...el.querySelectorAll('app-model-picker .list button')].map((b) => {
        if (b.classList.contains('more')) return b.textContent!.replace(/\s+/g, ' ').trim();
        const name = b.querySelector('.name')?.textContent?.trim() ?? '';
        const detail = b.querySelector('.detail')?.textContent?.trim() ?? '';
        const check = b.querySelector('.check') ? ' ✓' : '';
        return `${name}${detail ? ` | ${detail}` : ''}${check}`;
      });

    expect(tabs().map((b) => b.textContent!.trim())).toEqual(['private', 'work', 'github-copilot']);
    expect(tabs()[0].getAttribute('aria-selected')).toBe('true');
    expect(tabs()[0].querySelector('.dot')).not.toBeNull();
    expect(tabs()[2].querySelector('.dot')).toBeNull();

    // <= 4 models: shows all of them at once, without repeating the account name.
    expect(rows()).toEqual([
      'Claude Opus | 1M context · $15/$75 per MTok ✓',
      'Claude Sonnet | 1M context · $3/$15 per MTok',
    ]);
    expect(el.querySelector('app-model-picker .more')).toBeNull();

    // Tapping another account previews its models without switching the session.
    tabs()[2].click();
    await fixture.whenStable();
    expect(set).not.toHaveBeenCalled();
    expect(tabs()[2].getAttribute('aria-selected')).toBe('true');
    // The active-account dot stays on private while browsing github-copilot.
    expect(tabs()[0].querySelector('.dot')).not.toBeNull();
    expect(tabs()[2].querySelector('.dot')).toBeNull();

    // > 4 models: collapses to 3 + "All N models".
    expect(rows()).toEqual([
      'Claude Opus | 1M context',
      'Gemini 4 | 1M context',
      'GPT-6 | 400k context',
      'All 5 models expand_more',
    ]);

    el.querySelector<HTMLButtonElement>('app-model-picker .more')!.click();
    await fixture.whenStable();
    expect(rows()).toEqual([
      'Claude Opus | 1M context',
      'Gemini 4 | 1M context',
      'GPT-6 | 400k context',
      'GPT-6 mini | 400k context',
      'Qwen 4 | 128k context',
    ]);

    // Picking a model from another account switches the session and remembers it.
    el.querySelectorAll<HTMLButtonElement>('app-model-picker .list button')[4].click();
    expect(set).toHaveBeenCalledWith(model, 'github-copilot/qwen');
    expect(JSON.parse(localStorage.getItem('rho.recent-models')!)).toEqual([
      'github-copilot/qwen',
      'private/opus',
    ]);

    // Browsing away and back puts the recently picked model first in the short list.
    tabs()[1].click();
    await fixture.whenStable();
    tabs()[2].click();
    await fixture.whenStable();
    expect(rows()[0]).toBe('Qwen 4 | 128k context');

    expect(el.querySelector('.next')).toBeNull();
    picked.set({ model: 'github-copilot/qwen' });
    await fixture.whenStable();
    expect(el.querySelector('.next')?.textContent).toBe(
      'Qwen 4 (github-copilot) applies once this turn ends.',
    );
  });

  it('hides the account switcher when only one account is allowed and names it next to Model', async () => {
    const single: SelectOption = {
      id: 'model:/work',
      name: 'Model',
      type: 'select',
      category: 'model',
      currentValue: 'work/opus',
      options: [
        { value: 'work/opus', name: 'Claude Opus (work)', description: 'work/opus, 1M context' },
        {
          value: 'work/sonnet',
          name: 'Claude Sonnet (work)',
          description: 'work/sonnet, 1M context',
        },
      ],
    };
    TestBed.configureTestingModule({
      providers: [
        {
          provide: MAT_BOTTOM_SHEET_DATA,
          useValue: {
            title: signal('Work'),
            cwd: signal('/work'),
            project: signal(undefined),
            options: signal([single]),
            picked: signal({}),
            set: vi.fn(),
          },
        },
      ],
    });
    const fixture = TestBed.createComponent(SettingsSheet);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('h3')!.textContent!.replace(/\s+/g, ' ').trim()).toBe('Model · work');
    expect(el.querySelector('app-model-picker .accounts')).toBeNull();
    expect(el.querySelectorAll('app-model-picker .list button').length).toBe(2);
  });

  it('closes when dragged down by its top, not when the drag is cancelled', async () => {
    const dismiss = vi.fn();
    TestBed.configureTestingModule({
      providers: [
        { provide: MatBottomSheetRef, useValue: { dismiss } },
        {
          provide: MAT_BOTTOM_SHEET_DATA,
          useValue: {
            title: signal('T'),
            cwd: signal('/p'),
            project: signal(undefined),
            options: signal([]),
            picked: signal({}),
            set: vi.fn(),
          },
        },
      ],
    });
    Element.prototype.setPointerCapture ??= () => {};
    const fixture = TestBed.createComponent(SettingsSheet);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const header = el.querySelector('header')!;
    const pointer = (type: string, clientY: number) =>
      header.dispatchEvent(new MouseEvent(type, { clientY }));

    pointer('pointerdown', 100);
    pointer('pointermove', 180);
    expect(el.style.translate).toBe('0px 80px');
    pointer('pointercancel', 180);
    expect([dismiss.mock.calls.length, el.style.translate]).toEqual([0, '']);

    pointer('pointerdown', 100);
    pointer('pointermove', 300);
    pointer('pointerup', 300);
    expect(dismiss).toHaveBeenCalledOnce();
  });
});
