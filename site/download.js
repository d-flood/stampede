import { $, os, phone } from './dino.js';

const latest = 'https://github.com/d-flood/stampede/releases/latest/download/';
const command = (text) => `<div class="command"><code>${text}</code><button type="button">Copy</button></div>`;
const downloads = {
	'windows work': `<div class="actions"><a class="button" href="https://apps.microsoft.com/detail/9NN0T067T8KP">Get it from the Microsoft Store</a><a href="${latest}stampede-work-x86_64-windows.exe">Download the installer instead</a></div><p class="note">Needs Windows 11 24H2 or later on an Intel or AMD computer, and <a href="https://gitforwindows.org/">Git for Windows</a>. The Store keeps Stampede up to date. If you use the installer, Windows may warn you before it runs.</p>`,
	'windows code': `<p>Open PowerShell, paste this and press Enter.</p>${command(`irm ${latest}install.ps1 | iex`)}<p class="note">Needs Windows 11 24H2 or later on an Intel or AMD computer, and <a href="https://gitforwindows.org/">Git for Windows</a>.</p>`,
	'mac work': `<div class="actions"><a class="button" href="${latest}stampede-work-aarch64-macos.dmg">Download for Apple silicon</a><a href="${latest}stampede-work-x86_64-macos.dmg">Download for an Intel Mac</a></div><p class="note">Needs macOS 13 or later. Your Mac may block it the first time, because Stampede isn’t registered with Apple. If so, choose Open Anyway in System Settings → Privacy &amp; Security.</p>`,
	'mac code': `<p>Open Terminal, paste this and press Return.</p>${command(`curl -fsSL ${latest}install.sh | sh`)}<p class="note">Needs macOS 13 or later, on Apple silicon or Intel.</p>`,
	'linux work': `<p>Open a terminal, paste this and press Enter.</p>${command(`curl -fsSL ${latest}install.sh | sh -s -- --work`)}<p class="note">Works on most distributions from 2019 on that use systemd. It never asks for sudo.</p>`,
	'linux code': `<p>Open a terminal, paste this and press Enter.</p>${command(`curl -fsSL ${latest}install.sh | sh`)}<p class="note">Works on most distributions from 2019 on that use systemd. It never asks for sudo.</p>`,
};
const picker = $('.picker');
const result = $('.result');
const first = phone ? '<p>Stampede goes on your computer first. Your phone can join in once it’s running.</p>' : '';
const update = () => (result.innerHTML = first + downloads[`${picker.os.value} ${picker.edition.value}`]);
picker.os.value = os ?? 'windows';
if (new URLSearchParams(location.search).get('edition') === 'code') picker.edition.value = 'code';
picker.addEventListener('change', update);
document.addEventListener('click', async (event) => {
	const button = event.target.closest('.command button');
	if (!button) return;
	await navigator.clipboard.writeText(button.previousElementSibling.textContent);
	button.textContent = 'Copied';
	setTimeout(() => (button.textContent = 'Copy'), 1600);
});
update();
