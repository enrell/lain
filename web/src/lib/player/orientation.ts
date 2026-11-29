/*
 * How the picture is held: the screen's orientation in full screen and the
 * quarter turns given to a clip filmed on its side. The Android app has
 * the same four ways (Orientation.kt).
 *
 * - `auto`: the way the picture stands, on its side for a wide picture,
 *   upright for a tall one (a phone clip);
 * - `device`: the way the device is held (the lock is let go);
 * - `landscape`, `portrait`: always that way.
 *
 * A browser turns its screen only in full screen, and only where it can
 * (`screen.orientation.lock`, a phone or a tablet); elsewhere the choice
 * does nothing, and nothing is said about it.
 */

export type Orientation = 'auto' | 'device' | 'landscape' | 'portrait';
export const ORIENTATIONS: Orientation[] = ['auto', 'device', 'landscape', 'portrait'];
export type Turn = 0 | 90 | 180 | 270;
export const TURNS: Turn[] = [0, 90, 180, 270];

export function orientationOf(value: string | null | undefined): Orientation {
	return ORIENTATIONS.includes(value as Orientation) ? (value as Orientation) : 'auto';
}

export function turnOf(value: string | number | null | undefined): Turn {
	const n = Number(value);
	return TURNS.includes(n as Turn) ? (n as Turn) : 0;
}

/** The next quarter turn clockwise. */
export function nextTurn(turn: Turn): Turn {
	return TURNS[(TURNS.indexOf(turn) + 1) % TURNS.length];
}

/** Whether a turn lays the picture on its side. */
export function quarter(turn: Turn): boolean {
	return turn === 90 || turn === 270;
}

/** Width over height of the picture as shown, turned; null before its size is known. */
export function shownAspect(width: number, height: number, turn: Turn): number | null {
	if (!(width > 0) || !(height > 0)) return null;
	const aspect = width / height;
	return quarter(turn) ? 1 / aspect : aspect;
}

/** A picture this close to square has no way it stands. */
const SQUARE = 0.05;

/**
 * The orientation to lock the screen to in full screen, or null to let it
 * go (the device's own way). `auto` waits for the picture's size.
 */
export function lockFor(mode: Orientation, aspect: number | null): 'landscape' | 'portrait' | null {
	if (mode === 'landscape' || mode === 'portrait') return mode;
	if (mode === 'device' || aspect === null) return null;
	if (aspect > 1 + SQUARE) return 'landscape';
	if (aspect < 1 - SQUARE) return 'portrait';
	return null;
}

/**
 * The style that turns the picture's box. A quarter turn lays it out as
 * tall as its stage is wide (container units of the stage, which is a
 * size container), centred, so the turned picture fits the stage as it
 * would untouched.
 */
export function turnStyle(turn: Turn): string {
	if (turn === 0) return '';
	if (turn === 180) return 'transform: rotate(180deg)';
	return `inset: auto; left: 50%; top: 50%; width: 100cqh; height: 100cqw; transform: translate(-50%, -50%) rotate(${turn}deg)`;
}

/**
 * The stacked band's shape on an upright phone: the picture's own, as
 * shown, so a tall clip takes the height it needs instead of a 16:9 band
 * with bars on both sides (the band is capped in height by its class).
 */
export function bandAspect(aspect: number | null): number {
	if (aspect === null) return 16 / 9;
	return Math.min(2.4, Math.max(0.5, aspect));
}
