import { wall, type Automation, type Day, type Schedule, type Trigger } from '#lib/automations.svelte.ts';

export const days: Record<Day, string> = { mon: 'Mon', tue: 'Tue', wed: 'Wed', thu: 'Thu', fri: 'Fri', sat: 'Sat', sun: 'Sun' };
const weekdays: Day[] = ['mon', 'tue', 'wed', 'thu', 'fri'];

/** A schedule being edited, which keeps what was typed for each kind while the user compares them. */
export type Draft = { kind: Trigger['kind']; at: string; time: string; days: Day[]; every: number; unit: number; late?: number };

export function drafted({ trigger, nextDue }: Automation): Draft {
	const at = wall(trigger.kind === 'once' ? trigger.at : (nextDue ?? Date.now() + 3_600_000), trigger.zone);
	const every = trigger.kind === 'interval' ? trigger.every : 60;
	const unit = every % 60 ? 1 : 60;
	return { kind: trigger.kind, at, time: trigger.kind === 'weekly' ? trigger.time : at.slice(11), days: trigger.kind === 'weekly' ? trigger.days : weekdays, every: every / unit, unit };
}

/** What to ask the Host for, leaving out what stays the same. */
export function changed(was: Draft, now: Draft): Schedule {
	const at = now.at !== was.at ? now.at : undefined;
	if (now.kind === 'once') return { at: was.kind === 'once' ? at : now.at };
	if (now.kind === 'weekly') return was.kind === 'weekly' && was.time === now.time && was.days.join() === now.days.join() ? {} : { repeat: { time: now.time, days: now.days } };
	if (now.kind === 'event' || (was.kind === 'interval' && was.every * was.unit === now.every * now.unit && !at)) return {};
	return { at, repeat: { every_minutes: now.every * now.unit } };
}

const DAY = 24 * 60;

/** How many minutes late a draft may start, and what else the user can choose. The Host settles on the same when nothing is chosen. */
export function lateness(automation: Automation, { kind, every, unit, late }: Draft): { minutes: number; choices: number[] } {
	const works = !['notify', 'analysis'].includes(automation.steps[0].kind);
	const once = kind === 'once';
	const usual = (automation.trigger.kind === 'once') === once ? automation.grace / 60_000 : works ? 15 : once ? DAY : 240;
	const most = Math.min(works ? 15 : DAY, kind === 'interval' ? every * unit || DAY : DAY);
	const wanted = Math.min(late ?? usual, most);
	const minutes = wanted <= 1 ? 0 : wanted;
	return { minutes, choices: [...new Set([0, 5, 15, 60, 240, DAY, minutes])].filter((choice) => choice <= most).sort((a, b) => a - b) };
}

export function span(minutes: number): string {
	const [count, unit] = minutes % 60 ? [minutes, 'minute'] : [minutes / 60, 'hour'];
	return `${count} ${unit}${count === 1 ? '' : 's'}`;
}

/** What sets a rule off again and again, as the user reads it. */
export function repeats(trigger: Exclude<Trigger, { kind: 'once' }>): string {
	if (trigger.kind === 'interval') return `Every ${trigger.every === 60 ? 'hour' : span(trigger.every)}`;
	if (trigger.kind === 'weekly') {
		const [hour, minute] = trigger.time.split(':').map(Number);
		const time = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit', timeZone: 'UTC' }).format(Date.UTC(2030, 0, 7, hour, minute));
		const on = trigger.days.length === 7 ? 'day' : trigger.days.join() === weekdays.join() ? 'weekday' : new Intl.ListFormat('en').format(trigger.days.map((day) => days[day]));
		return `Every ${on} at ${time}`;
	}
	const chat = trigger.chat ? `“${trigger.chat.title}”` : 'a Chat';
	const epic = trigger.epic && `“${trigger.epic.title}”`;
	if (trigger.on === 'chat_waiting') return `When ${chat} waits for you`;
	if (trigger.on === 'turn_finished') return `When ${chat} finishes a turn, whether or not its task is done`;
	if (trigger.on === 'run_finished') return epic ? `When the Run of ${epic} finishes` : 'When a Run finishes';
	return trigger.ticket ? `When Ticket ${trigger.ticket} of ${epic} merges` : epic ? `When a Ticket of ${epic} merges` : 'When a Ticket merges';
}
