export const moon = {
	period: 0,
	tilt: 12,
	easing: 'ease-in-out',
};

export function remaining(start, now, duration) {
	return Math.max(0, start + duration - now);
}
