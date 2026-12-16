// Loaded by the packaged typescript-language-features extension in its normal (non-TSGO) registration.
const path = require('node:path');
const languages = ['typescript', 'typescriptreact', 'javascript', 'javascriptreact'];

const removedResolutions = ['node', 'node10', 'classic'];
const classicModules = ['amd', 'umd', 'system', 'none'];

// Package-name `extends` are not followed.
function effectiveOptions(file, read, chain, cache) {
	if (cache.has(file)) return cache.get(file);
	const config = read(file);
	if (!config) return {};
	const next = new Set(chain).add(file);
	let options = {};
	for (const base of [config.extends].flat()) {
		if (typeof base !== 'string') continue;
		const normalized = base.replace(/\\/g, '/');
		if (!/^\.\.?\//.test(normalized) && !path.isAbsolute(normalized)) continue;
		let target = path.resolve(path.dirname(file), normalized);
		if (read(target) === undefined && !target.endsWith('.json')) target += '.json';
		if (!next.has(target)) options = { ...options, ...effectiveOptions(target, read, next, cache) };
	}
	const merged = { ...options, ...config.compilerOptions };
	cache.set(file, merged);
	return merged;
}

function removedTs7Option(file, read) {
	const reads = new Map();
	const readOnce = path => {
		if (!reads.has(path)) reads.set(path, read(path));
		return reads.get(path);
	};
	const options = effectiveOptions(file, readOnce, new Set(), new Map());
	if (options.baseUrl != null) return 'baseUrl';
	const resolution = typeof options.moduleResolution === 'string' ? options.moduleResolution.toLowerCase() : undefined;
	if (resolution && removedResolutions.includes(resolution)) return `moduleResolution: ${options.moduleResolution}`;
	const module = typeof options.module === 'string' ? options.module.toLowerCase() : undefined;
	if (options.moduleResolution == null && module && classicModules.includes(module)) return `module: ${options.module}`;
	return undefined;
}
exports.removedTs7Option = removedTs7Option;

function workspaceRemovedOption(folderPaths, read) {
	for (const folder of folderPaths) {
		for (const name of ['tsconfig.json', 'jsconfig.json']) {
			const option = removedTs7Option(path.join(folder, name), read);
			if (option) return { name, option };
		}
	}
	return undefined;
}
exports.workspaceRemovedOption = workspaceRemovedOption;

function useTsrs(config, plugins) {
	return config.get('js/ts.experimental.useTsrs', true) && !plugins.length
		&& !['js/ts.tsdk.path', 'typescript.tsdk', 'js/ts.tsserver.node.path', 'typescript.tsserver.nodePath'].some(key => config.get(key));
}
exports.useTsrs = useTsrs;

let parserWarned = false;
function readJsonc(file) {
	let parse;
	try {
		({ parse } = require('jsonc-parser'));
	} catch {
		if (!parserWarned) {
			parserWarned = true;
			console.error('tsrs: cannot load jsonc-parser, skipping the TypeScript 7 options check');
		}
		return undefined;
	}
	try {
		return parse(require('node:fs').readFileSync(file, 'utf8'), undefined, { allowTrailingComma: true }) ?? {};
	} catch {
		return undefined;
	}
}
exports.readJsonc = readJsonc;

// Feed the same lazy activation hook as tsserver. Base commands and task providers retain the
// upstream Lazy and switch the window to tsserver if they actually need its protocol.
exports.create = function (pluginManager, lazyClientHost) {
	const vscode = require('vscode');
	if (!useTsrs(vscode.workspace.getConfiguration(), pluginManager.plugins)) return undefined;
	const keepsTsserver = folderPaths => {
		const found = workspaceRemovedOption(folderPaths, readJsonc);
		if (found) console.log(`tsrs: ${found.name} uses ${found.option}, which TypeScript 7 removed; using tsserver`);
		return !!found;
	};
	const rootPaths = () => (vscode.workspace.workspaceFolders ?? []).map(folder => folder.uri.fsPath);

	let disposed = false;
	let client;
	let started = false;
	async function start() {
		if (disposed || lazyClientHost.hasValue) return;
		started = true;
		if (keepsTsserver(rootPaths())) {
			void lazyClientHost.value;
			return;
		}
		try {
			const { LanguageClient } = require('vscode-languageclient/node');
			const command = path.join(__dirname, '../tsrs', process.platform === 'win32' ? 'tsrs.exe' : 'tsrs');
			client = new LanguageClient('tsrs', 'TypeScript (tsrs)', { command, args: ['--lsp', '--stdio'] }, {
				documentSelector: languages.map(language => ({ language })),
			});
			await client.start();
		} catch (error) {
			if (!disposed) {
				console.error('Cannot start tsrs, falling back to tsserver', error);
				void lazyClientHost.value;
			}
		}
	}
	const folders = vscode.workspace.onDidChangeWorkspaceFolders(event => {
		if (started && keepsTsserver(event.added.map(folder => folder.uri.fsPath))) void lazyClientHost.value;
	});
	return {
		activation: new (require('./utils/lazy').Lazy)(start),
		dispose() {
			if (disposed) return;
			disposed = true;
			folders.dispose();
			client?.dispose().catch(error => console.error('Cannot stop tsrs', error));
		},
	};
};
