import { updateAssistants } from '#lib/assistants.svelte.ts';
import { integrationsView, type Review, type Revision } from '#lib/integrations.svelte.ts';
import IntegrationItem from '#lib/integrations/IntegrationItem.svelte';
import Integrations from '#lib/integrations/Integrations.svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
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
const proposal: Review = { id: 'tend', status: 'proposed', revision: 1, pending: first, pendingText: 'echo "<i>one</i>"\n', pendingProgram: '/bin/sh', activeProgram: '/bin/sh', updatedAt: 0 };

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

test('a Chat only points to Home, where the decision is made', async () => {
	const { sent, change } = host(proposal);
	onTestFinished(() => void Object.assign(integrationsView, { open: false, id: undefined }));
	const view = await render(IntegrationItem, { integrationId: 'tend', name: 'Tend' });
	await view.getByRole('button', { name: 'Review at Home' }).click();
	expect({ ...integrationsView }).toEqual({ open: true, id: 'tend' });
	expect(sent).toEqual([]);
	expect(view.container.textContent).not.toContain('one');
	change({ ...proposal, status: 'declined', pending: undefined, pendingText: undefined });
	await expect.element(view.getByText('You declined this. Nothing was installed.')).toBeVisible();
	expect(view.getByRole('button').elements()).toEqual([]);
});
