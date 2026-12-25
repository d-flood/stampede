import { duration } from '#lib/chat/agents.ts';
import type { ComputeJob } from '#lib/device.svelte.ts';

const STOPPING = 'Stopping';
const LEADS = { queued: 'Queued for', preparing: 'Preparing on', running: 'Running on', collecting: 'Collecting from' } as const;

export function live(job: ComputeJob): job is ComputeJob & { phase: keyof typeof LEADS } {
	return job.phase in LEADS;
}

/** Where a live job is and why: while it waits, before where, so a long list of destinations truncates first; `subject` starts the sentence. */
export function progress(job: ComputeJob & { phase: keyof typeof LEADS }, subject?: string): string {
	const stopping = job.phase === 'running' && job.reason === STOPPING;
	const [verb, preposition] = (stopping ? 'Stopping on' : LEADS[job.phase]).split(' ');
	const start = subject ? `${subject} ${verb.toLowerCase()}` : verb;
	if (job.phase === 'queued' && job.reason) return `${start} · ${job.reason} · ${preposition} ${job.destination}`;
	const where = `${start} ${preposition} ${job.destination}`;
	return job.reason && !stopping ? `${where} · ${job.reason}` : where;
}

export function outcome(job: ComputeJob): string {
	const took = job.endedAt === undefined ? '' : ` after ${duration(job.endedAt - (job.startedAt ?? job.submittedAt))}`;
	if (job.phase === 'completed') return `${job.exitCode ? `Exited ${job.exitCode}` : 'Succeeded'} on ${job.destination}${took}`;
	return job.reason ?? (job.phase === 'cancelled' ? 'Cancelled' : 'Failed');
}
