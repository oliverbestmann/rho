import { fitScale, zoom } from './diagram-viewer';

describe('DiagramViewer', () => {
  it('zooms around a point, which stays where it is', () => {
    const v = zoom({ x: 10, y: -20, scale: 1, turn: 0 }, 2, 50, 50);
    expect(v.scale).toBe(2);
    // The point 40, 70 from the diagram centre is still under 50, 50 at twice the scale.
    expect([v.x + 40 * 2, v.y + 70 * 2]).toEqual([50, 50]);
  });

  it('fits a turned diagram by its height', () => {
    // 16 px margin on each side: 400 by 800 for the diagram.
    const size = { width: 800, height: 200 };
    expect(fitScale(size, 0, 432, 832)).toBe(0.5);
    expect(fitScale(size, 90, 432, 832)).toBe(1);
  });
});
