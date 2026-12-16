import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { render } from './release-notes.ts';

const template = readFileSync(new URL('../../.github/RELEASE_TEMPLATE.md', import.meta.url), 'utf8');
const draft = template.replace(/\{\{(?!channel|version|upstream|release|assets|compare|chart)[^{}]+\}\}/g, 'example')
	.replaceAll('| | | |', '| 1 | 2 | 4 |').replace('| | | - |', '| 1 | 2 | - |');
const tag = 'v1.151.0.1';
const previous = 'v1.150.0.1';

test('the chart and full table use the same medians, with an independent scale for each panel', () => {
	const { notes, svg } = render(draft.replace('1 | 2 | 4', '0 | 0 | 0'), tag, previous);
	expect(notes).toContain('Stable · RSCode 1.151.0.1 · VS Code 1.151.0');
	expect(notes).toContain('/compare/v1.150.0.1...v1.151.0.1');
	expect(notes).toContain('/port/results/releases/v1.151.0.1.svg');
	expect(notes).toContain('| First window (s) | 0 | 0 | 0 |');
	expect(svg).toContain('width="0.00"');
	expect(svg).toContain('width="43.00"');
	expect(svg).toContain('>1 MiB</text>');
	expect(svg).not.toContain('NaN');
});

test('Insiders links target the pre-release, never latest', () => {
	const { notes } = render(draft, tag + '-insider', previous);
	expect(notes).toContain('Insiders · RSCode 1.151.0.1-insider');
	expect(notes).toContain('/download/v1.151.0.1-insider/RSCodeUserSetup-arm64-1.151.0.1-insider.exe');
	expect(notes).not.toContain('/latest');
});

test('incomplete drafts, wrong tags and invalid measurements fail before writing', () => {
	expect(() => render(template, tag, previous)).toThrow('Fill in');
	expect(() => render(draft, tag + '-beta', previous)).toThrow();
	expect(() => render(draft.replace('1 | 2', ' | 2'), tag, previous)).toThrow();
	expect(() => render(draft.replace('1 | 2', '<svg> | 2'), tag, previous)).toThrow();
	expect(() => render(draft.replace('Peak RSS', 'Peak footprint'), tag, previous)).toThrow();
});
