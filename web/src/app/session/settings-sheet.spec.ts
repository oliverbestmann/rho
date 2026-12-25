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
  currentValue: 'a/opus',
  options: [
    { value: 'o/gpt', name: 'GPT (openai)' },
    { value: 'g/opus', name: 'Claude Opus (github-copilot)' },
    { value: 'a/sonnet', name: 'Claude Sonnet (anthropic)', description: 'a/sonnet, 1M context' },
    { value: 'a/opus', name: 'Claude Opus (anthropic)', description: 'a/opus, 1M context' },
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

  it('lists the current and recent models, then all by name and provider, and keeps a pick as recent', async () => {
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
    expect([...el.querySelectorAll('h3')].map((h) => h.textContent)).toEqual(['Model', 'Profile']);
    const rows = () =>
      [...el.querySelectorAll('app-model-picker button')].map((b) => b.textContent!.trim());
    expect(rows()).toEqual([
      expect.stringMatching(/Claude Opus.*anthropic · 1M context/),
      'All 4 models expand_more',
    ]);
    el.querySelector<HTMLButtonElement>('app-model-picker .more')!.click();
    await fixture.whenStable();
    expect(rows()).toEqual([
      expect.stringMatching(/Claude Opus.*anthropic/),
      expect.stringMatching(/Claude Opus.*github-copilot/),
      expect.stringMatching(/Claude Sonnet.*anthropic/),
      expect.stringMatching(/GPT.*openai/),
    ]);
    el.querySelectorAll<HTMLButtonElement>('app-model-picker button')[3].click();
    expect(set).toHaveBeenCalledWith(model, 'o/gpt');
    expect(JSON.parse(localStorage.getItem('rho.recent-models')!)).toEqual(['a/opus']);

    expect(el.querySelector('.next')).toBeNull();
    picked.set({ model: 'o/gpt' });
    await fixture.whenStable();
    expect(el.querySelector('.next')?.textContent).toBe(
      'GPT (openai) applies once this turn ends.',
    );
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
