import { automationsView, openAutomations, updateAutomations, type Automation, type Occurrence, type Step, type Target } from '#lib/automations.svelte.ts';
import AutomationItem from '#lib/automations/AutomationItem.svelte';
import Automations from '#lib/automations/Automations.svelte';
import Report from '#lib/automations/Report.svelte';
import { afterEach, expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';

const NINE = Date.UTC(2030, 0, 7, 14);
const reminder: Automation = {
	id: 'ferns',
	revision: 1,
	status: 'proposed',
	project: { id: 'garden', path: '/home/me/garden' },
	origin: { chatId: 'chat', title: 'Plants' },
	trigger: { kind: 'once', at: NINE, zone: 'America/New_York' },
	steps: [{ kind: 'notify', message: 'Water the ferns' }],
	delivery: { kind: 'devices' },
	grace: 86_400_000,
	expiresAt: NINE + 86_400_000,
	updatedAt: NINE - 86_400_000,
	occurrences: 0
};
const occurrence: Occurrence = {
	id: 1,
	revision: 1,
	cause: 'scheduled',
	dueAt: NINE,
	startedAt: NINE,
	outcome: 'running',
	unseen: true,
	steps: [{ step: reminder.steps[0], attempt: 1, outcome: 'running' }],
	deliveries: [{ attempt: 1, outcome: 'running' }]
};

const open: Target = { kind: 'chat', id: 'open', title: 'Garden plans' };

function answering(...responses: Response[]) {
	return vi.spyOn(globalThis, 'fetch').mockImplementation(async (url) => (String(url).endsWith('/destinations') ? Response.json([open]) : (responses.shift() ?? new Response(null, { status: 204 }))));
}

const sent = (host: ReturnType<typeof answering>) => host.mock.calls.filter(([, init]) => init?.body).map(([url, init]) => [url, JSON.parse(String(init!.body))]);

afterEach(() => {
	updateAutomations({ paused: false, automations: [] });
	Object.assign(automationsView, { open: false, id: undefined, occurrence: undefined });
});

test('a change from another Device ends an edit, and approval names the revision on screen', async () => {
	const host = answering(new Response('This Automation changed since you last saw it. Review it again.', { status: 409 }));
	updateAutomations({ paused: false, automations: [reminder] });
	const view = await render(AutomationItem, { id: 'ferns', inChat: true });
	await expect.element(view.getByText('Nothing is sent until you approve')).toBeVisible();

	await view.getByRole('button', { name: 'Edit' }).click();
	await expect.element(view.getByLabelText('Time in America/New_York')).toHaveValue('2030-01-07T09:00');
	await view.getByLabelText('Message').fill('Water the ferns twice');
	const moved: Automation = { ...reminder, revision: 2, trigger: { kind: 'once', at: NINE + 3_600_000, zone: 'America/New_York' }, steps: [{ kind: 'notify', message: 'Mist the ferns' }] };
	updateAutomations({ paused: false, automations: [moved] });
	await expect.element(view.getByRole('alert')).toMatchTextContent('changed while you were editing');
	await expect.element(view.getByRole('button', { name: 'Save and approve' })).toBeDisabled();
	await view.getByRole('button', { name: 'Discard' }).click();
	await expect.element(view.getByRole('heading', { name: 'Mist the ferns' })).toBeVisible();

	await view.getByRole('button', { name: 'Approve' }).click();
	await expect.element(view.getByRole('alert')).toMatchTextContent('Review it again');
	expect(sent(host)).toEqual([['/api/automations/ferns', { action: 'approve', revision: 2 }]]);
	updateAutomations({ paused: false, automations: [{ ...moved, revision: 3, status: 'scheduled', approvedAt: NINE - 60_000 }] });
	await view.getByRole('button', { name: 'Edit' }).click();
	await view.getByLabelText('Message').fill('Mist them');
	await view.getByRole('button', { name: 'Save and approve' }).click();
	await expect.element(view.getByRole('button', { name: 'Pause' })).toBeVisible();
	expect(sent(host).at(-1)).toEqual(['/api/automations/ferns', { action: 'edit', revision: 3, message: 'Mist them' }]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('pausing every Automation blocks new starts while work in flight stays on show', async () => {
	const host = answering();
	const sending: Automation = { ...reminder, status: 'finished', approvedAt: NINE, occurrences: 1, latest: occurrence };
	const waiting: Automation = { ...reminder, id: 'moss', status: 'scheduled', steps: [{ kind: 'notify', message: 'Mist the moss' }], nextDue: NINE, approvedAt: NINE };
	updateAutomations({ paused: false, automations: [waiting, sending] });
	const view = await render(Automations, { visible: false });
	const run = view.getByRole('button', { name: 'Run now' });
	await expect.element(run).toBeEnabled();
	await view.getByRole('switch', { name: 'Pause all Automations' }).click();
	expect(sent(host)).toEqual([['/api/automations/paused', true]]);
	updateAutomations({ paused: true, automations: [waiting, sending] });
	await expect.element(run).toBeDisabled();
	await expect.element(view.getByText(/1 already in progress may still finish/)).toBeVisible();
	await expect.element(view.getByText('Sending…')).toBeVisible();

	const settled: Occurrence = { ...occurrence, cause: 'manual', dueAt: undefined, outcome: 'uncertain', deliveries: [{ attempt: 1, outcome: 'uncertain', error: 'The push service did not answer.' }] };
	updateAutomations({ paused: true, automations: [waiting, { ...sending, latest: settled, unseen: true }] });
	await expect.element(view.getByText('May not have arrived')).toBeVisible();
	await expect.element(view.getByText('Run by you')).toBeVisible();
	await expect.element(view.getByText('The push service did not answer.')).toBeVisible();
	expect(host).toHaveBeenCalledTimes(1);
	await view.rerender({ visible: true });
	await expect.poll(() => sent(host).at(-1)).toEqual(['/api/automations/ferns', { action: 'seen' }]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('reports held up for one reason are repaired or dismissed together, and viewing them settles nothing', async () => {
	const chat: Target = { kind: 'chat', id: 'closed', title: 'Plants' };
	const failed: Occurrence = { ...occurrence, outcome: 'succeeded', unseen: false, steps: [{ ...occurrence.steps[0], outcome: 'succeeded' }], deliveries: [{ to: chat, attempt: 2, outcome: 'failed', error: 'That Chat is closed.' }] };
	const incident = { occurrence: failed, reports: 3, error: 'That Chat is closed.', since: NINE, dismissed: false };
	const held: Automation = { ...reminder, status: 'finished', approvedAt: NINE, delivery: { kind: 'report', to: chat, push: false }, occurrences: 3, latest: { ...failed, id: 3 }, undelivered: [incident] };
	const host = answering();
	updateAutomations({ paused: false, automations: [held] });
	openAutomations('ferns', 1);
	const view = await render(Automations);

	const stuck = view.getByRole('region', { name: 'Not delivered' }).getByRole('group', { name: 'Undelivered' });
	await expect.element(stuck).toMatchTextContent('Tried 2 times');
	await expect.element(stuck).toMatchTextContent('This holds up 3 reports');
	expect(host).not.toHaveBeenCalled();
	await stuck.getByRole('button', { name: 'Retry delivery' }).click();
	await stuck.getByRole('button', { name: 'Deliver elsewhere…' }).click();
	const deliver = stuck.getByRole('button', { name: 'Deliver', exact: true });
	await expect.element(deliver).toBeDisabled();
	await stuck.getByLabelText('Deliver all 3 to').selectOptions('Garden plans');
	await deliver.click();
	await stuck.getByRole('button', { name: 'Dismiss' }).click();
	expect(sent(host).map(([, action]) => action)).toEqual([
		{ action: 'deliver', occurrence: 1 },
		{ action: 'deliver', occurrence: 1, to: { kind: 'chat', id: 'open' } },
		{ action: 'dismiss', occurrence: 1 }
	]);

	updateAutomations({ paused: false, automations: [{ ...held, undelivered: [{ ...incident, dismissed: true }] }] });
	const finished = view.getByRole('region', { name: 'Finished' });
	await expect.element(finished.getByRole('button', { name: 'Retry delivery' })).toBeVisible();
	await expect.element(finished.getByRole('button', { name: 'Dismiss' })).not.toBeInTheDocument();
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('a call is approved by exactly what it will do, and what ended its approval must be reviewed first', async () => {
	const host = answering();
	const step = { kind: 'call', integration: 'lamp', name: 'Lamp', revision: 1, digest: 'a'.repeat(64), tool: 'glow', url: 'http://lamp.example/mcp', arguments: { room: '<b>porch</b>', level: 3 }, target: 'room' } as const;
	const call: Automation = { ...reminder, project: undefined, assistant: 'home', steps: [step], delivery: { kind: 'quiet' }, expiresAt: NINE + 900_000 };
	updateAutomations({ paused: false, automations: [call] });
	const view = await render(AutomationItem, { id: 'ferns' });
	await expect.element(view.getByRole('heading', { name: 'Run glow on <b>porch</b>' })).toBeVisible();
	for (const shown of ['room: "<b>porch</b>"', 'level: 3', 'http://lamp.example/mcp']) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();
	await view.getByRole('button', { name: 'Edit' }).click();
	expect(view.getByLabelText('Message').elements()).toEqual([]);
	await view.getByLabelText('Deliver to').selectOptions('My Devices');
	await view.getByRole('button', { name: 'Save and approve' }).click();
	expect(sent(host).at(-1)![1]).toEqual({ action: 'edit', revision: 1, delivery: { push: false } });

	const held = 'Lamp is now revision 2, not the revision 1 this was approved for.';
	const blocked: Occurrence = { ...occurrence, outcome: 'blocked', steps: [{ step, attempt: 1, outcome: 'blocked', error: held }], deliveries: [] };
	updateAutomations({ paused: false, automations: [{ ...call, revision: 2, held, occurrences: 1, latest: blocked }] });
	await expect.element(view.getByText('Not done')).toBeVisible();
	await expect.element(view.getByText('Nothing was sent to Lamp.')).toBeVisible();
	expect(view.getByRole('button', { name: 'Approve' }).elements()).toEqual([]);
	await view.getByRole('button', { name: 'Review current version' }).click();
	expect(sent(host).at(-1)![1]).toEqual({ action: 'rebind', revision: 2 });

	const done: Occurrence = { ...blocked, outcome: 'succeeded', steps: [{ step, attempt: 1, outcome: 'succeeded', evidence: 'lamp glowing' }] };
	updateAutomations({ paused: false, automations: [{ ...call, revision: 2, status: 'finished', approvedAt: NINE, occurrences: 1, latest: done }] });
	await expect.element(view.getByRole('region', { name: 'Answer from Lamp' })).toHaveTextContent('lamp glowing');
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('a warning and its sign-out share one card that is extended, explained and never offered as approved once unproven', async () => {
	const host = answering();
	const den = { kind: 'call', integration: 'den', name: 'Den', revision: 1, digest: 'a'.repeat(64), url: 'http://den.example/mcp' } as const;
	const find = { ...den, role: 'find', tool: 'who', arguments: { person: 'mia' }, target: 'person' } as const;
	const warn = { ...den, role: 'warn', tool: 'show', arguments: { text: 'Bedtime' } } as const;
	const signOut = { ...den, role: 'sign_out', tool: 'log_off', arguments: {} } as const;
	const shown = NINE + 120_000;
	const waiting: Occurrence = { ...occurrence, nextAt: shown + 300_000, deliveries: [], steps: [{ step: find, attempt: 1, outcome: 'succeeded' }, { step: warn, attempt: 1, outcome: 'succeeded', confirmedAt: shown }, { step: signOut, attempt: 1, outcome: 'running' }] };
	const bedtime: Automation = { ...reminder, project: undefined, assistant: 'home', status: 'scheduled', approvedAt: NINE - 60_000, steps: [find, warn, signOut], delivery: { kind: 'quiet' }, signOutAt: shown + 300_000, expiresAt: NINE + 1_200_000, occurrences: 1, latest: waiting };
	updateAutomations({ paused: false, automations: [bedtime] });
	const view = await render(AutomationItem, { id: 'ferns' });
	await expect.element(view.getByRole('heading', { name: 'Warn mia, then sign out 5 minutes later' })).toBeVisible();
	await expect.element(view.getByText(/The warning was on screen by .*9:02.*Signs out at .*9:07/)).toBeVisible();
	await expect.element(view.getByText(/9:20.*signs nobody out/)).toBeVisible();
	await view.getByRole('button', { name: 'Extend' }).click();
	await view.getByRole('menuitem', { name: '30 minutes' }).click();
	await expect.poll(() => sent(host).at(-1)?.[1]).toEqual({ action: 'edit', revision: 1, later: 30 });

	const held = 'Den didn’t confirm that the warning was on screen.';
	const stopped: Occurrence = { ...waiting, nextAt: undefined, outcome: 'blocked', steps: [waiting.steps[0], { step: warn, attempt: 1, outcome: 'uncertain', error: held }, { step: signOut, attempt: 1, outcome: 'blocked' }] };
	updateAutomations({ paused: false, automations: [{ ...bedtime, status: 'proposed', approvedAt: undefined, held, latest: stopped }] });
	await expect.element(view.getByText('Not signed out')).toBeVisible();
	await expect.element(view.getByText('The warning may have been shown.')).toBeVisible();
	expect(view.getByRole('button', { name: /^(Approve|Extend)$/ }).elements()).toEqual([]);
	await view.getByRole('button', { name: 'Only warn, now' }).click();
	expect(sent(host).at(-1)![1]).toEqual({ action: 'warn', revision: 1 });
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('sandboxed logic and a Host program each show all that was approved, and history tells them apart', async () => {
	answering();
	const den = { kind: 'call', integration: 'den', name: 'Den', revision: 1, digest: 'a'.repeat(64), url: 'http://den.example/mcp' } as const;
	const logic: Step = { kind: 'logic', name: 'Who is home', code: 'if ann != state:\n    porch()', inputs: ['ann'], actions: ['porch'] };
	const read = { ...den, role: 'read', tool: 'who', arguments: { person: 'ann' } } as const;
	const use = { ...den, tool: 'glow', arguments: { room: 'porch' } } as const;
	const steps = [logic, read, use];
	const partway: Occurrence = { ...occurrence, outcome: 'failed', deliveries: [], steps: [{ step: logic, attempt: 1, outcome: 'failed', error: 'The sandbox stopped unexpectedly.' }, { step: read, attempt: 1, outcome: 'succeeded', evidence: 'ann is in' }, { step: use, attempt: 1, outcome: 'succeeded', evidence: 'lamp glowing' }] };
	const deciding: Automation = { ...reminder, project: undefined, assistant: 'home', steps, state: ['ben'], occurrences: 1, latest: partway };
	updateAutomations({ paused: false, automations: [deciding] });
	const view = await render(AutomationItem, { id: 'ferns' });
	await expect.element(view.getByRole('region', { name: 'Python of Who is home' })).toMatchTextContent('if ann != state:');
	for (const shown of ['person: "ann"', 'room: "porch"', '["ben"]', 'Stopped partway', 'Used glow of Den.']) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();
	expect(view.getByText(/outside Stampede’s sandbox/).elements()).toEqual([]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);

	const pinned = (path: string) => ({ path, digest: 'b'.repeat(64) });
	const program: Step = { kind: 'program', ...pinned('/usr/bin/python3'), arguments: ['/home/me/tidy.py', '--deep'], files: [pinned('/home/me/tidy.py')], requires: { git: pinned('/usr/bin/git') } };
	const ran: Occurrence = { ...occurrence, outcome: 'succeeded', deliveries: [], steps: [{ step: program, attempt: 1, outcome: 'succeeded', evidence: 'tidied 3 files' }] };
	updateAutomations({ paused: false, automations: [{ ...deciding, state: undefined, steps: [program], latest: ran }] });
	await expect.element(view.getByRole('heading', { name: 'Run tidy.py' })).toBeVisible();
	for (const shown of ['/usr/bin/python3', '--deep', '/usr/bin/git', 'Host program']) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();
	await expect.element(view.getByText(/outside Stampede’s sandbox/)).toBeVisible();
	await expect.element(view.getByRole('region', { name: 'What it printed' })).toHaveTextContent('tidied 3 files');
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('a reminder becomes a rule whose next times, zone and late policy are shown before it is approved', async () => {
	const host = vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (!String(url).endsWith('/preview')) return String(url).endsWith('/destinations') ? Response.json([open]) : new Response(null, { status: 204 });
		const { repeat } = JSON.parse(String(init!.body));
		return repeat?.days?.length === 0 ? new Response('Choose at least one day.', { status: 409 }) : Response.json([NINE, NINE + 86_400_000]);
	});
	updateAutomations({ paused: false, automations: [{ ...reminder, status: 'scheduled', nextDue: NINE, approvedAt: NINE - 60_000 }] });
	const view = await render(AutomationItem, { id: 'ferns' });
	await view.getByRole('button', { name: 'Edit' }).click();
	await expect.element(view.getByLabelText('If late')).toHaveDisplayValue('Still start up to 24 hours late');
	await view.getByRole('radio', { name: 'On days' }).click();
	await expect.element(view.getByLabelText('Time in America/New_York')).toHaveValue('09:00');
	await expect.element(view.getByLabelText('If late')).toHaveDisplayValue('Still start up to 4 hours late');
	await expect.element(view.getByText(/Mon, Jan 7, 2030.*9:00.*EST/)).toBeVisible();
	const days = view.getByRole('group', { name: 'Days' });
	for (const day of ['Mon', 'Tue', 'Wed', 'Thu', 'Fri']) await days.getByRole('button', { name: day }).click();
	await expect.element(view.getByRole('alert')).toMatchTextContent('Choose at least one day.');
	await days.getByRole('button', { name: 'Sun' }).click();
	await expect.element(view.getByRole('alert')).not.toBeInTheDocument();
	await view.getByLabelText('If late').selectOptions('Skip it');
	await view.getByRole('button', { name: 'Save and approve' }).click();
	await expect.poll(() => sent(host).at(-1)).toEqual(['/api/automations/ferns', { action: 'edit', revision: 1, message: 'Water the ferns', repeat: { time: '09:00', days: ['sun'] }, late_minutes: 0 }]);

	const often: Automation = { ...reminder, trigger: { kind: 'interval', from: NINE, every: 90, zone: 'America/New_York' }, grace: 5_400_000, expiresAt: undefined };
	updateAutomations({ paused: false, automations: [often] });
	await expect.element(view.getByText('Every 90 minutes America/New_York')).toBeVisible();
	await expect.element(view.getByText(/Tue, Jan 8, 2030.*9:00.*EST/)).toBeVisible();
	await expect.element(view.getByText('Still sends up to 90 minutes late, once for the latest it missed')).toBeVisible();
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('a rule that waits for events says what set it off, what it passed over and what it may have missed', async () => {
	answering();
	const event = '“Plants” finished a turn';
	const ran: Occurrence = { ...occurrence, cause: 'event', event, skipped: 2, startedAt: NINE + 120_000, outcome: 'succeeded', unseen: false, deliveries: [] };
	const watching: Automation = { ...reminder, status: 'scheduled', approvedAt: NINE, trigger: { kind: 'event', on: 'turn_finished', zone: 'America/New_York', chat: { ...open, title: 'Plants' } }, grace: 14_400_000, expiresAt: undefined, occurrences: 1, latest: ran };
	updateAutomations({ paused: false, automations: [watching] });
	const view = await render(AutomationItem, { id: 'ferns' });
	for (const shown of ['Watching', 'When “Plants” finishes a turn, whether or not its task is done', 'On an event', event, '2 other events started nothing of their own.']) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();
	await expect.element(view.getByText(/^Happened .*9:00/)).toBeVisible();
	const lost = 'Stampede lost track of some Chats for a moment, so this may have missed one.';
	updateAutomations({ paused: false, automations: [{ ...watching, latest: { ...ran, id: 2, event: lost, gap: true, skipped: undefined, outcome: 'missed' } }] });
	await expect.element(view.getByText('May have missed one', { exact: true })).toBeVisible();
	await expect.element(view.getByText(lost)).toBeVisible();
	await view.getByRole('button', { name: 'Edit' }).click();
	expect(view.getByRole('radiogroup').elements()).toEqual([]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
});

test('an analysis and a message to an Agent are approved and remembered as different things, and a report loads nothing', async () => {
	answering();
	const briefing: Step = { kind: 'analysis', name: 'Weekday briefing', instructions: 'What changed,\nbriefly.', rig: 'writer' };
	const window = { from: NINE - 86_400_000, until: NINE, count: 0 };
	const quiet: Occurrence = { ...occurrence, outcome: 'succeeded', deliveries: [], window, steps: [{ step: briefing, attempt: 1, outcome: 'succeeded' }] };
	const thread: Target = { kind: 'thread', id: 'today', title: 'Today' };
	const analysed: Automation = { ...reminder, project: undefined, assistant: 'home', steps: [briefing], delivery: { kind: 'report', to: thread, push: false }, occurrences: 1, latest: quiet };
	updateAutomations({ paused: false, automations: [analysed] });
	const view = await render(AutomationItem, { id: 'ferns' });
	for (const shown of ['writer', 'Only what Home may read', 'Nothing runs until you approve exactly these instructions', 'Nothing new']) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();
	await expect.element(view.getByText(/^Nothing changed .* so no Agent ran\.$/)).toBeVisible();
	const written: Occurrence = { ...quiet, window: { ...window, count: 2, gaps: ['1 conversation is still working, left for the next report.'] }, steps: [{ step: briefing, attempt: 1, outcome: 'succeeded', evidence: '- Beds' }], deliveries: [{ to: thread, attempt: 1, outcome: 'failed', error: 'That Thread no longer exists.' }] };
	updateAutomations({ paused: false, automations: [{ ...analysed, latest: written }] });
	for (const shown of ['Not delivered', 'New Chat', 'That Thread no longer exists.', written.window!.gaps![0]]) await expect.element(view.getByText(shown, { exact: true })).toBeVisible();

	const message: Step = { kind: 'prompt', to: open, text: 'Water the ferns.' };
	updateAutomations({ paused: false, automations: [{ ...analysed, steps: [message], delivery: { kind: 'quiet' }, latest: { ...quiet, window: undefined, steps: [{ step: message, attempt: 1, outcome: 'succeeded' }] } }] });
	await expect.element(view.getByText('Message to an Agent', { exact: true })).toBeVisible();
	await expect.element(view.getByText(/Not sent if that Agent isn’t running/)).toBeVisible();
	expect(view.getByText('New Chat', { exact: true }).elements()).toEqual([]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);

	const report = await render(Report, { report: { automation: 'ferns', occurrence: 1, title: 'Weekday briefing', text: '- **Beds** ![plan](https://garden.example/?beds)', at: NINE } });
	await expect.element(report.getByRole('link', { name: 'plan' })).toHaveAttribute('href', 'https://garden.example/?beds');
	expect(report.getByRole('img').elements()).toEqual([]);
});
