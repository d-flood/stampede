import { test, expect } from './fixtures.ts';
import { openProject, showSidebar, newTab } from './shell.ts';

test('sidebar width screenshots', async ({page}, {project}) => {
	await openProject(page, 'alpha');
	const sidebar = await showSidebar(page);
	if (project.name === 'desktop') {
		const handle = page.getByRole('separator', { name: 'Resize sidebar' });
		for (let i = 0; i < 4; i++) await handle.press('ArrowRight');
		await page.reload();
		await expect(handle).toHaveAttribute('aria-valuenow', '296');
		await sidebar.getByRole('button', {name:'desktop.txt',exact:true}).click();
		await newTab(page, 'Terminal');
		await page.getByRole('tab', {name:/desktop.txt/}).dragTo(page.locator('main'), {targetPosition:{x:720,y:320}});
		await expect(page.locator('.divider[role=separator]')).toBeVisible();
	}
	await expect(sidebar).toBeVisible();
	for (const colorScheme of ['light', 'dark'] as const) {
		await page.emulateMedia({colorScheme});
		await expect(page.locator('body')).toHaveCSS('background-color', colorScheme === 'light' ? 'rgb(249, 250, 250)' : /^(?!rgb\(249, 250, 250\))/);
		await page.screenshot({path:'/tmp/zz-sidebar-width-'+project.name+'-'+colorScheme+'.png',scale:'css',animations:'disabled'});
	}
});
