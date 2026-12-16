import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const version = '7.1.0-rc.5';
// npm dist.integrity for each native @tsrs package. No install scripts or runtime downloads.
const hashes: Record<string, string> = {
	'darwin-arm64': 'aQ3DaVQvjWqUvCOdnGQyn5bQyu5PqWWHp5jQUEpyy6u1CtZE5omlc9a9V+1HKTdA6B/mAyAKsMMFAT3LOvdWOA==',
	'darwin-x64': 'ovs5JXIgkdLVsFMcUfENjwNWMGvSpDwhRtgxflfNh/0S7AhSzpz/TrAP0n5iHBWE8Vxku4bUG7dTISdC46bbrA==',
	'linux-x64-gnu': '3CCnVIg9t/1cZen3dHOrFQ1XI643Rs2e63I54o1Eiw3lfiuSKlovCr5UhdZTBJoXNnCABIX7iJePr2LOqYx2nA==',
	'linux-arm64-gnu': 'NUwJuK+tzQJMTZdjn+70F0YN54Fzf1n06w3hZUOvVBQFVNeMX9qStZ/m9tRuhXzPvlyfks4nH/d5LbFcNaNlPw==',
	'win32-x64': 'IM86k72cyhEzFz4SrNS2CvAeh+Psn2DulOOUW9OCKgzjv4hXfXDGTRZO6XoWnrgOPyp192Bhouc+LAR7HCzD3w==',
	'win32-arm64': 'AarprvHG3wldRBsYp4X4Y6CYDmj16lMoumZyDcA1WxSdk2y3GbbDntyAuGazmiJdo1hBw8sgwOOqG+4BsZobJg==',
};

export async function copyTsrs(extension: string, platform: string, arch: string) {
	const target = platform + '-' + arch + (platform === 'linux' ? '-gnu' : '');
	if (!hashes[target]) throw new Error('Unsupported tsrs target ' + target);
	const name = target + '-' + version + '.tgz';
	const cache = join(import.meta.dir, '../../../native/target/tsrs');
	mkdirSync(cache, { recursive: true });
	const archive = join(cache, name);
	const valid = (bytes: Buffer) => new Bun.CryptoHasher('sha512').update(bytes).digest('base64') === hashes[target];
	if (!existsSync(archive) || !valid(readFileSync(archive))) {
		const response = await fetch('https://registry.npmjs.org/@tsrs/' + target + '/-/' + name);
		if (!response.ok) throw new Error(name + ': HTTP ' + response.status);
		const bytes = Buffer.from(await response.arrayBuffer());
		if (!valid(bytes)) throw new Error(name + ': SHA-512 mismatch');
		writeFileSync(archive, bytes);
	}
	const sdk = join(extension, 'tsrs');
	mkdirSync(sdk, { recursive: true });
	await Bun.$`tar -xzf ${archive} -C ${sdk} --strip-components=1`;
	rmSync(join(sdk, 'tsgo.exe'), { force: true });
	if (platform !== 'win32') chmodSync(join(sdk, 'tsrs'), 0o755);
	cpSync(join(import.meta.dir, 'tsrs.js'), join(extension, 'out', 'tsrs.js'));
	return sdk;
}
