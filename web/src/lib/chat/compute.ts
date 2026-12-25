import { duration } from '#lib/chat/agents.ts';
import type { ComputeJob } from '#lib/device.svelte.ts';

const STOPPING = 'Stopping';
const LEADS = { queued: 'Queued for', preparing: 'Preparing on', running: 'Running on', collecting: 'Collecting from' } as const;

export function live(job: ComputeJob): job is ComputeJob & { phase: keyof typeof LEADS } {
	return job.phase in LEADS;
}

/** Where a live job is and, while it waits, why before where, so a long destination truncates first; `subject` starts the sentence. */
export function progress(job: ComputeJob & { phase: keyof typeof LEADS }, subject?: string): string {
	const lead = job.phase === 'running' && job.reason === STOPPING ? 'Stopping on' : LEADS[job.phase];
	const [verb, preposition] = lead.split(' ');
	const start = subject ? `${subject} ${verb.toLowerCase()}` : verb;
	return job.phase === 'queued' && job.reason ? `${start} · ${job.reason} · ${preposition} ${job.destination}` : `${start} ${preposition} ${job.destination}`;
}

export function outcome(job: ComputeJob): string {
	const took = job.endedAt === undefined ? '' : ` after ${duration(job.endedAt - (job.startedAt ?? job.submittedAt))}`;
	if (job.phase === 'completed') return `${job.exitCode ? `Exited ${job.exitCode}` : 'Succeeded'} on ${job.destination}${took}`;
	return job.reason ?? (job.phase === 'cancelled' ? 'Cancelled' : 'Failed');
}
