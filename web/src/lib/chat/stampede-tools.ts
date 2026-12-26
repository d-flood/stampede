import type { ToolCall } from '#lib/device.svelte.ts';

type Labels = [active: string, past: string];

const tools: Record<string, Labels> = {
	list_rigs: ['Checking available Rigs', 'Checked available Rigs'],
	delegate_to_rig: ['Asking another Rig for help', 'Asked another Rig for help'],
	read_subagent: ['Checking a Subagent’s progress', 'Checked a Subagent’s progress'],
	wait_for_subagent: ['Waiting for a Subagent’s reply', 'Waited for a Subagent’s reply'],
	ask_questions: ['Preparing questions for you', 'Asked you for input'],
	stage_command: ['Preparing a command for you to run', 'Prepared a command for you to run'],
	read_terminal: ['Reading Terminal output', 'Read Terminal output'],
	run_compute: ['Running a command with Compute', 'Ran a command with Compute'],
	search_project: ['Searching Project files', 'Searched Project files'],
	project_automation: ['Preparing an Automation', 'Prepared an Automation'],
	home_projects: ['Looking across your Projects', 'Looked across your Projects'],
	linked_chats: ['Working with Linked Chats', 'Worked with Linked Chats'],
	home_memory: ['Working on its memory', 'Worked on its memory'],
	assistant_integrations: ['Working on integrations', 'Worked on integrations'],
	use_integration: ['Using an MCP server', 'Used an MCP server'],
	render_html: ['Preparing a preview', 'Prepared a preview'],
	render_media: ['Showing an image or recording', 'Showed an image or recording'],
	pr_review: ['Reviewing a pull request', 'Reviewed a pull request'],
	epic: ['Working on the Epic', 'Worked on the Epic'],
	browser_status: ['Checking the browser connection', 'Checked the browser connection'],
	browser_tabs: ['Managing browser tabs', 'Managed browser tabs'],
	browser_navigate: ['Opening a web page', 'Opened a web page'],
	browser_snapshot: ['Reading a web page', 'Read a web page'],
	browser_screenshot: ['Taking a screenshot', 'Took a screenshot'],
	browser_screenshot_diff: ['Comparing screenshots', 'Compared screenshots'],
	browser_pdf: ['Saving a page as a PDF', 'Saved a page as a PDF'],
	browser_scroll: ['Scrolling the page', 'Scrolled the page'],
	browser_wait_for: ['Waiting for the page', 'Waited for the page'],
	browser_console: ['Reading browser messages', 'Read browser messages'],
	browser_network: ['Checking network requests', 'Checked network requests'],
	browser_recording: ['Managing a browser recording', 'Managed a browser recording'],
	browser_click: ['Clicking on the page', 'Clicked on the page'],
	browser_fill: ['Filling in a form', 'Filled in a form'],
	browser_type: ['Typing on the page', 'Typed on the page'],
	browser_press: ['Pressing a key', 'Pressed a key'],
	browser_select: ['Choosing an option', 'Chose an option'],
	browser_hover: ['Moving the pointer', 'Moved the pointer'],
	browser_drag: ['Dragging an item', 'Dragged an item'],
	browser_upload: ['Uploading a file', 'Uploaded a file'],
	browser_dialog: ['Responding to a browser prompt', 'Responded to a browser prompt'],
	browser_eval: ['Running code on the page', 'Ran code on the page'],
	browser_execute: ['Running code in the browser', 'Ran code in the browser'],
	browser_settings: ['Managing browser settings', 'Managed browser settings'],
	browser_emulate: ['Adjusting the page view', 'Adjusted the page view'],
	browser_webmcp: ['Using a tool on the page', 'Used a tool on the page'],
	browser_handoff: ['Waiting for you in the browser', 'Handed the browser to you'],
	browser_demonstrate: ['Watching your demonstration', 'Watched your demonstration']
};

const prefix = /^(?:mcp__stampede_chat__|mcp_stampede_chat_|stampede_chat[._])([a-z0-9_]+)$/;

function labels(name: string): Labels | undefined {
	const tool = prefix.exec(name)?.[1];
	if (!tool) return;
	if (Object.hasOwn(tools, tool)) return tools[tool];
	return tool.startsWith('browser_') ? ['Using the browser', 'Used the browser'] : ['Using Stampede', 'Used Stampede'];
}

export function activityLabel(activity: string) {
	return activity.startsWith('Using ') ? labels(activity.slice(6))?.[0] ?? activity : activity;
}

export function stampedeLabel(call: ToolCall, active = false) {
	if (call.kind !== 'mcp' && call.kind !== 'other') return;
	const pair = labels(call.name);
	if (!pair) return;
	return pair[active || call.status === 'running' || call.status === 'failed' ? 0 : 1];
}
