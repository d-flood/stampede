import type { Agent } from '#lib/config.svelte.ts';
import type { Component } from 'svelte';
import Claude from '~icons/simple-icons/claude';
import OpenAI from '~icons/simple-icons/openai';
import Copilot from '~icons/simple-icons/githubcopilot';
import Gemini from '~icons/simple-icons/googlegemini';
import OpenCode from '~icons/simple-icons/opencode';

export const logos: Record<Agent, Component> = { 'claude-code': Claude, codex: OpenAI, copilot: Copilot, antigravity: Gemini, opencode: OpenCode };
export const agentNames: Record<Agent, string> = { 'claude-code': 'Claude Code', codex: 'Codex', copilot: 'GitHub Copilot', antigravity: 'Google Antigravity', opencode: 'OpenCode' };

const units: [Intl.RelativeTimeFormatUnit, number][] = [
	['year', 31_536_000],
	['month', 2_592_000],
	['week', 604_800],
	['day', 86_400],
	['hour', 3_600],
	['minute', 60]
];
const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto', style: 'short' });

export function ago(time: number): string {
	const seconds = (time - Date.now()) / 1000;
	const [unit, size] = units.find(([, size]) => Math.abs(seconds) >= size) ?? units[units.length - 1];
	return relative.format(Math.round(seconds / size), unit);
}

export function age(time: number, now: number): string {
	const minutes = Math.max(0, Math.floor((now - time) / 60_000));
	if (minutes === 0) return 'now';
	if (minutes < 60) return `${minutes}m`;
	if (minutes < 1440) return `${Math.floor(minutes / 60)}h`;
	return `${Math.floor(minutes / 1440)}d`;
}
