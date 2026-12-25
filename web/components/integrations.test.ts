import { updateAssistants } from '#lib/assistants.svelte.ts';
import { automationsView } from '#lib/automations.svelte.ts';
import { integrationsView, type Review, type Revision, type Runtime } from '#lib/integrations.svelte.ts';
import IntegrationItem from '#lib/integrations/IntegrationItem.svelte';
import Integrations from '#lib/integrations/Integrations.svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

const first: Revision = {
	kind: 'script',
	interpreter: 'sh',
	revision: 1,
	name: 'Tend',
	description: 'Tends one plant.',
	digest: '1'.repeat(64),
	claims: { dependencies: [], access: ['Writes tended.txt'], risks: [] },
	origin: { chatId: 'chat', title: '<b>Garden</b>', project: '/home/me/plants', own: false },
	createdAt: 0
};
const second: Revision = { ...first, revision: 2, digest: '2'.repeat(64) };
const proposal: Review = { id: 'tend', assistant: 'home', status: 'proposed', revision: 1, pending: first, pendingText: 'echo "<i>one</i>"\n', pendingProgram: '/bin/sh', activeProgram: '/bin/sh', updatedAt: 0 };

/** Serves `current` as the Host would, and tells the page it changed. */
function host(current: Review) {
	let integrated = 0;
	const sent: [string, unknown][] = [];
	let answer = new Response(null, { status: 204 });
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (init?.method === 'POST') {
			sent.push([String(url), JSON.parse(String(init.body))]);
			return answer.clone();
		}
		return Response.json(String(url).endsWith('/integrations') ? [current] : current);
	});
	const change = (next: Review) => {
		current = next;
		updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 1, threads: [], integrated: ++integrated }]);
	};
	change(current);
	onTestFinished(() => updateAssistants([]));
	return { sent, change, answers: (next: Response) => (answer = next) };
}

test('approval names the text on screen, and a newer one must be shown before it can be approved', async () => {
	const { sent, change, answers } = host(proposal);
	const onrun = vi.fn();
	const view = await render(Integrations, { onrun });
	const review = view.getByRole('region', { name: 'Needs review' });
	await expect.element(review.getByRole('region', { name: 'Text of Tend' })).toHaveTextContent('echo "<i>one</i>"');
	await expect.element(review.getByText('“<b>Garden</b>” in plants')).toBeVisible();
	await expect.element(review.getByText('Not stated').first()).toBeVisible();
	await expect.element(review.getByText(/This is executable code/)).toBeVisible();
	expect(view.getByRole('button', { name: /^Run/ }).elements()).toEqual([]);

	change({ ...proposal, revision: 2, pending: second, pendingText: 'echo two\n' });
	await expect.element(review.getByRole('alert')).toMatchTextContent(/A newer version was proposed/);
	await expect.element(review.getByText('echo "<i>one</i>"')).toBeVisible();
	await expect.element(review.getByRole('button', { name: 'Approve script' })).not.toBeInTheDocument();
	await review.getByRole('button', { name: 'Show the new version' }).click();
	await expect.element(review.getByText('echo two')).toBeVisible();
	answers(new Response('This proposal changed since you reviewed it. Review it again.', { status: 409 }));
	await review.getByRole('button', { name: 'Approve script' }).click();
	await expect.element(review.getByRole('alert')).toMatchTextContent(/Review it again/);
	expect(sent).toEqual([['/api/home/integrations/tend', { action: 'approve', revision: 2, digest: second.digest }]]);

	const update: Revision = { ...first, interpreter: 'python', revision: 3, digest: '3'.repeat(64) };
	change({ ...proposal, status: 'installed', revision: 3, active: second, activeText: 'echo two\n', pending: undefined, pendingText: undefined });
	const scripts = view.getByRole('region', { name: 'Scripts' });
	await expect.element(review).not.toBeInTheDocument();
	answers(Response.json({ terminalId: 'terminal' }));
	await scripts.getByRole('button', { name: 'Run…' }).click();
	expect(sent).toHaveLength(1);
	await scripts.getByLabelText('Arguments, one per line').fill('the ferns\n--twice');
	await scripts.getByRole('button', { name: 'Run in a Terminal' }).click();
	await expect.poll(() => onrun.mock.lastCall).toEqual(['terminal']);
	expect(sent.at(-1)).toEqual(['/api/home/integrations/tend/run', { revision: 2, digest: second.digest, arguments: ['the ferns', '--twice'] }]);

	change({ ...proposal, status: 'installed', revision: 3, active: second, activeText: 'echo two\n', pending: update, pendingText: undefined });
	await expect.element(review.getByRole('alert')).toMatchTextContent(/no longer matches what was submitted/);
	await expect.element(review.getByRole('button', { name: 'Approve update' })).toBeDisabled();
	change({ ...proposal, status: 'installed', revision: 3, active: second, activeText: 'echo two\n', pending: update, pendingText: 'echo three\n', pendingProgram: '/bin/python3', diff: '@@ -1,1 +1,1 @@\n-echo two\n+echo three\n' });
	await expect.element(review.getByRole('region', { name: 'Changes to Tend' })).toMatchTextContent(/-echo two\s*\+echo three/);
	await expect.element(review.getByText('/bin/python3')).toBeVisible();
	await expect.element(scripts.getByText('/bin/sh')).toBeVisible();
});

test('a server is approved by its address, and each tool by the definition on screen', async () => {
	const lamp: Revision = { ...first, kind: 'server', interpreter: undefined, credentials: [], name: 'Lamp', description: 'Lights the desk.' };
	const text = JSON.stringify({ transport: 'http', url: 'http://lamp.example/mcp' });
	const glow = { name: 'glow', description: 'Lights the lamp.', readOnly: false, digest: 'a', enabled: false, offered: true, changed: false };
	const { sent, change } = host({ id: 'lamp', assistant: 'home', status: 'proposed', revision: 1, pending: lamp, pendingText: text, updatedAt: 0 });
	const view = await render(Integrations, { onrun: vi.fn() });
	await expect.element(view.getByText(/Approving connects to lamp\.example.*isn’t encrypted/)).toBeVisible();
	await expect.element(view.getByText('http://lamp.example/mcp', { exact: true }).first()).toBeVisible();
	expect(view.getByRole('switch').elements()).toEqual([]);

	const step = { state: 'passed' } as const;
	const settled = { checking: false, runtimes: [], credentials: [], storage: { place: 'login keyring' } };
	const report = { installation: step, connection: step, authentication: step, discovery: step };
	const approved: Review = { id: 'lamp', assistant: 'home', status: 'installed', revision: 1, active: lamp, activeText: text, updatedAt: 0, rigs: [{ name: 'Claude', supported: true }, { name: 'Limited', supported: false }] };
	change({ ...approved, server: { ...settled, report, tools: [glow] } });
	await expect.element(view.getByText('Off in the settings of Limited')).toBeVisible();
	await view.getByRole('switch', { name: 'glow' }).click();
	expect(sent).toEqual([['/api/home/integrations/lamp/tools', { revision: 1, tool: 'glow', digest: 'a', enabled: true }]]);

	const blocked = { ...report, authentication: { state: 'blocked', detail: 'It asks for a sign-in or credential.' }, discovery: { state: 'pending' } } as const;
	change({ ...approved, server: { ...settled, report: blocked, tools: [{ ...glow, changed: true }] } });
	await expect.element(view.getByText('Needs repair')).toBeVisible();
	await expect.element(view.getByText('It asks for a sign-in or credential.')).toBeVisible();
	await expect.element(view.getByText(/The server changed this tool/)).toBeVisible();
	await view.getByRole('button', { name: 'Check again' }).click();
	expect(sent.at(-1)).toEqual(['/api/home/integrations/lamp/check', { revision: 1 }]);

	const dependents = [{ id: 'porch', label: 'Run glow on porch', status: 'scheduled' as const }];
	const saved = { ...settled, report, tools: [glow], credentials: [{ name: 'X-Key', savedAt: 1 }] };
	change({ ...approved, revision: 2, pending: { ...lamp, revision: 2, digest: '2'.repeat(64) }, pendingText: text, server: saved, dependents });
	const updating = view.getByRole('region', { name: 'Needs review' });
	await expect.element(updating.getByText(/Approving this update ends their approval/)).toBeVisible();
	const used = view.getByRole('region', { name: 'MCP servers' });
	await used.getByRole('button', { name: 'Turn off' }).click();
	expect(sent.at(-1)).toEqual(['/api/home/integrations/lamp', { action: 'disable', revision: 1 }]);
	await used.getByRole('button', { name: 'Remove…' }).click();
	await expect.element(used.getByText(/The Automation above will stop/)).toBeVisible();
	await used.getByRole('switch', { name: /Keep its secrets/ }).click();
	await used.getByRole('button', { name: 'Remove server' }).click();
	expect(sent.at(-1)).toEqual(['/api/home/integrations/lamp', { action: 'remove', revision: 1, keepSecrets: true }]);
	await used.getByRole('button', { name: 'Open Run glow on porch' }).click();
	expect([integrationsView.open, automationsView.open, automationsView.id]).toEqual([false, true, 'porch']);
});

test('a phone reviews a missing program and hands over a secret, which stays nowhere on it', async () => {
	const { innerWidth: width, innerHeight: height } = window;
	onTestFinished(() => page.viewport(width, height));
	await page.viewport(360, height);
	const gauge: Revision = { ...first, kind: 'server', interpreter: undefined, credentials: ['Authorization'], name: 'Gauge', description: 'Reads the gauge.' };
	const missing: Runtime = { program: 'uv', needs: '>=0.9', standing: 'missing', attempts: 1, setup: { kind: 'script', interpreter: 'sh', content: 'echo "<i>get uv</i>"\n', folder: '/data/runtime', digest: 'a' } };
	const report = { installation: { state: 'blocked', detail: 'Its setup was started, but this Host doesn\'t have uv.' }, connection: { state: 'pending' }, authentication: { state: 'pending' }, discovery: { state: 'pending' } } as const;
	const waiting = { checking: false, report, tools: [], runtimes: [missing], credentials: [{ name: 'Authorization' }], storage: { place: 'login keyring', problem: 'This Host has no login keyring. Set one up.' } };
	const review: Review = { id: 'gauge', assistant: 'home', status: 'installed', revision: 1, active: gauge, activeText: JSON.stringify({ transport: 'http', url: 'http://gauge.example/mcp' }), updatedAt: 0, server: waiting };
	const { sent, change, answers } = host(review);
	const onrun = vi.fn();
	const view = await render(Integrations, { onrun });
	await expect.element(view.getByText('Needs setup')).toBeVisible();
	await expect.element(view.getByRole('region', { name: 'Installer for uv' })).toHaveTextContent('echo "<i>get uv</i>"');
	await expect.element(view.getByText('This Host has no login keyring. Set one up.')).toBeVisible();
	expect(view.getByLabelText('Authorization').elements()).toEqual([]);

	answers(Response.json({ terminalId: 'setup' }));
	await view.getByRole('button', { name: 'Install uv again' }).click();
	expect(sent).toEqual([['/api/home/integrations/gauge/setup', { revision: 1, program: 'uv', digest: 'a', attempts: 1 }]]);
	change({ ...review, server: { ...waiting, runtimes: [{ ...missing, attempts: 2, terminalId: 'setup' }], storage: { place: 'login keyring' } } });
	await expect.element(view.getByRole('button', { name: /^Install/ })).not.toBeInTheDocument();
	await view.getByRole('button', { name: 'Open Terminal' }).click();
	expect(onrun).toHaveBeenCalledExactlyOnceWith('setup');

	const field = view.getByLabelText('Authorization');
	await expect.element(field).toHaveAttribute('type', 'password');
	await expect.element(view.getByText(/Sent only to gauge\.example, as a bearer token.*isn’t encrypted/)).toBeVisible();
	await field.fill('sentinel');
	answers(new Response('This Host’s login keyring is locked.', { status: 503 }));
	await view.getByRole('button', { name: 'Save' }).click();
	await expect.element(view.getByRole('alert')).toMatchTextContent(/keyring is locked/);
	expect(sent.at(-1)).toEqual(['/api/home/integrations/gauge/credentials', { revision: 1, name: 'Authorization', value: 'sentinel' }]);
	await expect.element(field).toHaveValue('');
	expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }, location.href, document.body.innerHTML])).not.toContain('sentinel');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(360);
});

test('a Chat only points to Home, where the decision is made', async () => {
	const { sent, change } = host(proposal);
	onTestFinished(() => void Object.assign(integrationsView, { open: false, id: undefined }));
	const view = await render(IntegrationItem, { integrationId: 'tend', name: 'Tend' });
	await view.getByRole('button', { name: 'Review at Home' }).click();
	expect({ ...integrationsView }).toEqual({ open: true, id: 'tend', assistant: 'home' });
	expect(sent).toEqual([]);
	expect(view.container.textContent).not.toContain('one');
	change({ ...proposal, status: 'declined', pending: undefined, pendingText: undefined });
	await expect.element(view.getByText('You declined this. Nothing was installed.')).toBeVisible();
	expect(view.getByRole('button').elements()).toEqual([]);
});
