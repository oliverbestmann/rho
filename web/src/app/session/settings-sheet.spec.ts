import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { MAT_BOTTOM_SHEET_DATA } from '@angular/material/bottom-sheet';
import { SelectOption } from './options';
import { SettingsSheet } from './settings-sheet';

const model: SelectOption = {
  id: 'model',
  name: 'Model',
  type: 'select',
  category: 'model',
  currentValue: 'a/opus',
  options: [
    { value: 'a/opus', name: 'Claude Opus (anthropic)', description: 'a/opus, 1M context' },
    { value: 'a/sonnet', name: 'Claude Sonnet (anthropic)', description: 'a/sonnet, 1M context' },
    { value: 'o/gpt', name: 'GPT (openai)' },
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

  it('lists the current and recent models, model first, and keeps a pick as recent', async () => {
    const set = vi.fn();
    TestBed.configureTestingModule({
      providers: [
        {
          provide: MAT_BOTTOM_SHEET_DATA,
          useValue: {
            title: signal('T'),
            cwd: signal('/p/rho'),
            project: signal('rho'),
            options: signal([profile, model]),
            set,
          },
        },
      ],
    });
    const fixture = TestBed.createComponent(SettingsSheet);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect([...el.querySelectorAll('h3')].map((h) => h.textContent)).toEqual(['Model', 'Profile']);
    const rows = () => [...el.querySelectorAll('.models button')].map((b) => b.textContent!.trim());
    expect(rows()).toEqual([
      expect.stringMatching(/Claude Opus.*anthropic · 1M context/),
      'All 3 models expand_more',
    ]);
    el.querySelector<HTMLButtonElement>('.models .more')!.click();
    await fixture.whenStable();
    expect(rows().length).toBe(3);
    el.querySelectorAll<HTMLButtonElement>('.models button')[2].click();
    expect(set).toHaveBeenCalledWith(model, 'o/gpt');
    expect(JSON.parse(localStorage.getItem('rho.recent-models')!)).toEqual(['a/opus']);
  });
});
