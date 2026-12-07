import { templates } from '#lib/config.svelte.ts';
import type { Capabilities, Choice, Setting } from '#lib/device.svelte.ts';

const settings: Setting[] = ['effort', 'model', 'speed', 'ultracode', 'mode'];
export function builtins(capabilities: Capabilities) {
	return [...settings, ...(capabilities.compacts ? ['compact'] : []), ...(capabilities.rewinds ? ['rewind'] : []), ...(capabilities.sideQuestions ? ['btw'] : [])];
}

export function describe(command: 'compact' | 'rewind' | 'btw', capabilities: Capabilities) {
	if (command === 'btw') return 'ask without interrupting';
	if (command === 'compact') return 'free up context';
	return capabilities.rewindsFiles ? 'conversation and tracked files' : 'conversation only; files unchanged';
}

export function offered(setting: Setting, choices: Record<Setting, Choice[]>) {
	return (setting !== 'speed' && setting !== 'ultracode') || choices[setting].length > 0;
}

export function matchChoice(list: Choice[], query: string) {
	const needle = query.trim().toLowerCase();
	return list.find((choice) => choice.value.toLowerCase() === needle || choice.label.toLowerCase() === needle);
}

export function filterChoices(list: Choice[], query: string) {
	const needle = query.trim().toLowerCase();
	if (!needle) return list;
	const exact = list.filter((choice) => choice.value.toLowerCase() === needle || choice.label.toLowerCase() === needle);
	const prefixed = list.filter((choice) => !exact.includes(choice) && (choice.label.toLowerCase().startsWith(needle) || choice.value.toLowerCase().startsWith(needle)));
	return [...exact, ...prefixed, ...list.filter((choice) => !exact.includes(choice) && !prefixed.includes(choice) && (choice.label.toLowerCase().includes(needle) || choice.value.toLowerCase().includes(needle)))];
}

/** Finds the slash command that leads `text`, if Stampede or the Agent knows it. */
export function recognize(text: string, projectId: string, capabilities: Capabilities, choices: Record<Setting, Choice[]>) {
	const [, name, value] = text.match(/^\/(\S+)(?: +([^\n]+))?/) ?? [];
	if (!name) return;
	const token = `/${name}`;
	if ((name === 'btw' || name === 'compact' || name === 'rewind') && builtins(capabilities).includes(name)) return { token, builtin: true, detail: describe(name, capabilities) };
	const setting = settings.find((setting) => setting === name && offered(setting, choices));
	if (setting) return { token, builtin: true, detail: value ? (matchChoice(choices[setting], value)?.label ?? '') : '' };
	const template = templates(projectId).find((template) => template.name === name);
	if (template) return { token, builtin: false, detail: template.description };
	const command = capabilities.commands.find((command) => command.name === name);
	if (command) return { token, builtin: false, detail: command.description || command.hint };
}

/** The Side question a `/btw` draft asks, when the Chat takes them. */
export function sideQuestion(text: string, capabilities: Capabilities) {
	if (capabilities.sideQuestions) return text.trimStart().match(/^\/btw(?:\s+|$)([\s\S]*)/)?.[1].trim();
}
