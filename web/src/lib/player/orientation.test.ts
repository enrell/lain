import { describe, expect, it } from 'vitest';
import { bandAspect, lockFor, nextTurn, orientationOf, shownAspect, turnOf, turnStyle } from './orientation';

describe('orientation', () => {
	it('locks to the way the picture stands, or as asked', () => {
		expect(lockFor('auto', null)).toBeNull();
		expect(lockFor('auto', 16 / 9)).toBe('landscape');
		expect(lockFor('auto', 9 / 16)).toBe('portrait');
		expect(lockFor('auto', 1)).toBeNull();
		expect(lockFor('device', 9 / 16)).toBeNull();
		expect(lockFor('landscape', 9 / 16)).toBe('landscape');
		expect(lockFor('portrait', 16 / 9)).toBe('portrait');
	});

	it('counts the turn in the shape as shown', () => {
		expect(shownAspect(0, 1080, 0)).toBeNull();
		expect(shownAspect(1920, 1080, 0)).toBeCloseTo(16 / 9);
		// A clip filmed on its side, turned a quarter, stands upright.
		expect(shownAspect(1920, 1080, 90)).toBeCloseTo(9 / 16);
		expect(shownAspect(1920, 1080, 180)).toBeCloseTo(16 / 9);
		expect(lockFor('auto', shownAspect(1920, 1080, 270))).toBe('portrait');
	});

	it('reads stored values and turns round', () => {
		expect(orientationOf('device')).toBe('device');
		expect(orientationOf('sideways')).toBe('auto');
		expect(turnOf('270')).toBe(270);
		expect(turnOf('45')).toBe(0);
		expect([0, 90, 180, 270].map((t) => nextTurn(t as 0))).toEqual([90, 180, 270, 0]);
	});

	it('swaps the box for a quarter turn only', () => {
		expect(turnStyle(0)).toBe('');
		expect(turnStyle(180)).toContain('rotate(180deg)');
		expect(turnStyle(90)).toContain('width: 100cqh');
		expect(turnStyle(90)).toContain('height: 100cqw');
	});

	it('gives a tall clip a tall band, within bounds', () => {
		expect(bandAspect(null)).toBeCloseTo(16 / 9);
		expect(bandAspect(9 / 16)).toBeCloseTo(9 / 16);
		expect(bandAspect(0.2)).toBe(0.5);
	});
});
