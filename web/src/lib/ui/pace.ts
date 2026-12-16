const FRAME = 16.25;

// Every frame of a mark redraws the area spanning all moving marks, so 120 Hz screens would double the work for steps too small to see.
// Marks whose period is a whole number of relay steps share the same frames.
export function pace({ target }: AnimationEvent) {
	for (const animation of (target as Element).getAnimations()) {
		const effect = animation.effect!;
		const started = Number(document.timeline.currentTime) - Number(animation.currentTime);
		effect.updateTiming({ easing: `steps(${Math.round(Number(effect.getTiming().duration) / FRAME)})` });
		animation.startTime = Math.round(started / FRAME) * FRAME;
	}
}
