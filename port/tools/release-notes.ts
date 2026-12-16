import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const template = readFileSync(join(import.meta.dir, '../../.github/RELEASE_TEMPLATE.md'), 'utf8');
const metrics = template.split('\n').filter(line => line.startsWith('| ')).slice(1).map(line => line.split('|')[1].trim());

const repo = 'https://github.com/rokartur/rscode';
const tagPattern = /^v(\d+\.\d+\.\d+)\.\d+(-insider)?$/;
const panels = [
	['First window (s)', 'First window', 's'],
	['Ready (s)', 'Ready (CPU settled)', 's'],
	['Peak footprint (MiB)', 'Peak memory', 'MiB'],
	['Idle CPU (% of a core)', 'Idle CPU', '%'],
] as const;

function chart(notes: string, version: string) {
	const table = notes.split('## Benchmark\n')[1]?.split('</details>')[0] ?? '';
	const rows = table.split('\n').filter(line => line.startsWith('|')).map(line => line.split('|').slice(1, -1).map(cell => cell.trim()));
	const apps = ['RSCode', 'VS Code', 'Zed'];
	if (rows.length !== metrics.length + 2 || !apps.every((app, index) => rows[0][index + 1]?.startsWith(app + ' '))) {
		throw new Error('Expected the benchmark rows for RSCode, VS Code and Zed');
	}
	const values = new Map<string, string[]>();
	for (const [label, ...cells] of rows.slice(2)) {
		if (!metrics.includes(label) || values.has(label) || cells.length !== 3 || !cells.every((cell, i) =>
			(/^\d+(\.\d+)?$/.test(cell) && Number.isFinite(Number(cell))) ||
			(label === 'Extension host footprint (MiB)' && i === 2 && cell === '-'))) {
			throw new Error('Check measurements for ' + label);
		}
		values.set(label, cells);
	}
	const plots = panels.map(([key, title, unit], i) => {
		const cells = values.get(key);
		if (!cells) throw new Error('Missing ' + key);
		const max = Math.max(...cells.map(Number)) || 1;
		return `<g transform="translate(${i % 2 * 392 + 12} ${Math.floor(i / 2) * 161 + 51})">
<rect width="380" height="149" rx="12" fill="var(--card)"/>
<text x="16" y="29" class="heading">${title}</text>
${cells.map((value, j) => `<g transform="translate(16 ${59 + j * 33})">
<text>${apps[j]}</text>
<rect x="76" y="-10" width="172" height="10" rx="5" fill="var(--track)"/>
<rect x="76" y="-10" width="${(172 * Number(value) / max).toFixed(2)}" height="10" rx="5" fill="${['#f3632f', '#418bd6', '#879299'][j]}"/>
<text x="348" text-anchor="end" font-weight="600">${value}${unit === '%' ? '' : ' '}${unit}</text>
</g>`).join('\n')}
</g>`;
	});
	return `<svg xmlns="http://www.w3.org/2000/svg" width="796" height="373" viewBox="0 0 796 373" role="img" aria-labelledby="title description">
<title id="title">RSCode ${version} compared with VS Code and Zed</title>
<desc id="description">${panels.map(([key]) => key + ' in that order: ' + values.get(key)!.join(', ')).join('. ')}</desc>
<style>
:root{--fg:#1f2328;--card:#f6f8fa;--track:#dfe5ec}
@media(prefers-color-scheme:dark){:root{--fg:#e6edf3;--card:#161b22;--track:#30363d}}
text{fill:var(--fg);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;font-size:15px;font-variant-numeric:tabular-nums}
.heading{font-size:18px;font-weight:600}
</style>
<text x="14" y="31" class="heading">RSCode ${version}</text>
<text x="782" y="31" text-anchor="end">Median · Lower is better</text>
${plots.join('\n')}
</svg>\n`;
}

export function render(draft: string, tag: string, previous: string) {
	const match = tagPattern.exec(tag);
	if (!match || !tagPattern.test(previous) || previous === tag) throw new Error('Expected distinct RSCode version tags');
	const version = tag.slice(1);
	const release = `${repo}/releases/tag/${tag}`;
	const image = `https://raw.githubusercontent.com/rokartur/rscode/main/port/results/releases/${tag}.svg`;
	const fields = new Map(Object.entries({
		channel: match[2] ? 'Insiders' : 'Stable', version, upstream: match[1], release,
		assets: `${repo}/releases/download/${tag}`, compare: `${repo}/compare/${previous}...${tag}`,
		chart: `![Startup, peak memory and idle CPU for RSCode, VS Code and Zed. Exact values below.](${image})`,
	}));
	if (!draft.includes('{{chart}}')) throw new Error('Missing {{chart}}');
	const notes = draft.replaceAll('\r\n', '\n').replace(/\{\{([^{}]+)\}\}/g, (field, name) => fields.get(name) ?? field);
	const missing = notes.match(/\{\{[^{}]+\}\}/g);
	if (missing) throw new Error('Fill in ' + missing.join(', '));
	return { notes, svg: chart(notes, version) };
}

if (import.meta.main) {
	const [file, tag, previous] = process.argv.slice(2);
	if (!previous) throw new Error('Usage: bun port/tools/release-notes.ts draft.md vCURRENT vPREVIOUS');
	const { notes, svg } = render(readFileSync(file, 'utf8'), tag, previous);
	const dir = join(import.meta.dir, '../results/releases');
	mkdirSync(dir, { recursive: true });
	writeFileSync(join(dir, tag + '.svg'), svg);
	process.stdout.write(notes);
}
