import './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';

const corePackage = new URL('../../web-client/packages/core/package.json', import.meta.url).href;

const stubs = {
	'$core/stores/accountKeys.svelte': `
export class OwnKeyUnconfirmedError extends Error {}
export async function requireConfirmedOwnKey() {}`,
	'$core/keystore/keystore-client': `
export const keystore = {
	async getPublicKey() { return { ok: true, publicKeyArmored: 'own', fingerprint: new Uint8Array([1, 2, 3, 4]) }; },
	async encrypt({ plaintext }) { return { ok: true, ciphertext: plaintext }; },
	async decrypt({ ciphertextBinary }) { return { ok: true, plaintext: new TextDecoder().decode(ciphertextBinary) }; }
};`,
	'$core/api/types': `export class ApiCallError extends Error {}`
};

const hooks = `
import { createRequire } from 'node:module';
import { readFile } from 'node:fs/promises';
const stubs = ${JSON.stringify(stubs)};
const corePackage = ${JSON.stringify(corePackage)};
let ts;
export async function resolve(specifier, context, next) {
	if (Object.hasOwn(stubs, specifier)) {
		return { url: 'data:text/javascript,' + encodeURIComponent(stubs[specifier]), shortCircuit: true };
	}
	return next(specifier, context);
}
export async function load(url, context, next) {
	if (!url.includes('/mail/collections/') || !url.endsWith('.ts')) return next(url, context);
	ts ??= createRequire(corePackage)('typescript');
	const source = await readFile(new URL(url), 'utf8');
	const out = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022, verbatimModuleSyntax: true }
	});
	return { format: 'module', source: out.outputText, shortCircuit: true };
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

const tree = await import('../../web-client/packages/core/src/mail/collections/tree.ts');
const rules = await import('../../web-client/packages/core/src/mail/collections/rules.ts');
const seal = await import('../../web-client/packages/core/src/mail/collections/seal.ts');

const dir = new URL('../../fixtures/collections/', import.meta.url);
mkdirSync(dir, { recursive: true });

const write = (name, value) =>
	writeFileSync(new URL(name, dir), JSON.stringify(value, null, '\t') + '\n');

function node(id, parentId, position, name, extra = {}) {
	return {
		id,
		kind: 'folder',
		parentId,
		position,
		rev: 1,
		name,
		color: null,
		favorite: false,
		sealed: false,
		...extra
	};
}

const nested = [
	node('work', null, 1024, 'Work'),
	node('clients', 'work', 1024, 'Clients'),
	node('acme', 'clients', 1024, 'Acme'),
	node('globex', 'clients', 2048, 'Globex'),
	node('archive', 'work', 2048, 'Archive'),
	node('home', null, 2048, 'Home'),
	node('family', 'home', 1024, 'Family'),
	node('trips', 'home', 1024, 'Trips'),
	node('orphan', 'gone', 512, 'Orphan'),
	node('loop-a', 'loop-b', 1024, 'Loop A'),
	node('loop-b', 'loop-a', 1024, 'Loop B')
];

const tieNames = [
	'beta',
	'Alpha',
	'alpha',
	'Émile',
	'emile',
	'Émile',
	'Zed',
	'zed',
	'ß',
	'ss',
	'straße',
	'strasse',
	'10',
	'9',
	'_x',
	'-x',
	'a b',
	'ab',
	'ä',
	'b',
	'Ørsted',
	'Oslo',
	'Ångström',
	'Zürich',
	'çà',
	'İstanbul',
	'Ελλάδα',
	'Привет',
	'日本',
	'🙂',
	'O’Brien',
	'OBrien',
	'x2',
	'x10',
	'Æther',
	'aether'
];
const ties = tieNames.map((name, i) => node(`t${String(i).padStart(2, '0')}`, null, 4096, name));

const fractional = [
	node('p1', null, 1.5, 'One and a half'),
	node('p2', null, 1, 'One'),
	node('p3', null, -10, 'Negative'),
	node('p4', null, 1e12, 'Huge'),
	node('p5', null, 1, 'one')
];

const ordered = tree.orderTree(nested);
const allIds = [...nested.map((n) => n.id), 'gone', 'missing'];

const expansions = [
	[],
	['work'],
	['work', 'clients'],
	['clients'],
	['home'],
	['work', 'clients', 'home', 'archive', 'acme']
];

const queries = ['', '   ', 'ac', 'ACME', 'a', 'é', 'emile', 'zzz', ' fam ', 'o', 'work', 'Work / Clients', 'İ'];

const filterSet = tree.orderTree([
	...nested,
	node('emile', 'home', 4096, 'Émile'),
	node('istanbul', 'home', 5120, 'İstanbul')
]);

const siblingList = ['a', 'b', 'c', 'd'];

write('tree.json', {
	order: [
		{ nodes: nested, entries: ordered },
		{ nodes: ties, entries: tree.orderTree(ties) },
		{ nodes: fractional, entries: tree.orderTree(fractional) }
	],
	visible: expansions.map((expanded) => ({
		expanded,
		ids: tree.visibleEntries(ordered, new Set(expanded)).map((e) => e.id)
	})),
	ancestors: allIds.map((id) => ({ id, ids: tree.ancestorIds(ordered, id) })),
	siblings: allIds.map((id) => ({ id, ids: tree.siblingIds(ordered, id) })),
	children: allIds.map((id) => ({ id, ids: tree.childIds(nested, id) })),
	subtree: allIds.map((id) => ({ id, ids: tree.subtreeIds(nested, id) })),
	nextPosition: [null, 'work', 'clients', 'acme', 'home', 'missing'].map((parentId) => ({
		parentId,
		position: tree.nextPosition(nested, parentId)
	})),
	filter: {
		entries: filterSet,
		cases: queries.map((query) => ({ query, ids: tree.filterEntries(filterSet, query).map((e) => e.id) }))
	},
	moveAmongSiblings: [
		['a', -1],
		['a', 0],
		['a', 2],
		['d', 0],
		['b', 3],
		['c', 10],
		['zzz', 1]
	].map(([id, toIndex]) => ({
		ids: siblingList,
		id,
		toIndex,
		result: tree.moveAmongSiblings(siblingList, id, toIndex)
	}))
});

const chain = Array.from({ length: 16 }, (_, i) =>
	node(`d${i + 1}`, i === 0 ? null : `d${i}`, 1024, `Depth ${i + 1}`)
);

const ruleNodes = [
	...nested.filter((n) => !n.id.startsWith('loop')),
	node('emile-nfc', 'home', 4096, 'Émile'),
	node('locked', 'home', 5120, '', { sealed: true }),
	node('label-clients', 'work', 1024, 'Clients', { kind: 'label' }),
	node('label-root', null, 1024, 'Root label', { kind: 'label' }),
	node('stack', null, 8192, 'Stack'),
	node('stack-child', 'stack', 1024, 'Stack child'),
	node('stack-grandchild', 'stack-child', 1024, 'Stack grandchild'),
	node('root-clients', null, 9216, 'Clients'),
	...chain
];

const padded120 = '  ' + 'a'.repeat(120) + '  ';
const names = [
	['folder', 'work', ''],
	['folder', 'work', '   '],
	['folder', 'work', '﻿'],
	['folder', 'work', '\u0085'],
	['folder', 'work', ' Ok　'],
	['folder', 'work', padded120],
	['folder', 'work', 'a'.repeat(121)],
	['folder', 'work', '🙂'.repeat(60)],
	['folder', 'work', '🙂'.repeat(61)],
	['folder', 'work', 'a/b'],
	['folder', 'work', 'Clients'],
	['folder', 'work', 'clients'],
	['folder', 'work', ' CLIENTS '],
	['folder', 'work', 'Clíents'],
	['folder', 'work', 'Clients', 'clients'],
	['folder', 'home', 'Émile'],
	['folder', 'home', 'émile'],
	['folder', 'home', ''],
	['folder', 'home', 'Locked'],
	['folder', null, 'clients'],
	['folder', null, 'Work'],
	['folder', 'clients', 'Clients'],
	['label', 'work', 'Clients'],
	['label', 'work', 'Other'],
	['label', null, 'root label'],
	['folder', null, 'İstanbul'],
	['folder', null, 'ß']
].map(([kind, parentId, name, selfId]) => ({
	kind,
	parentId,
	name,
	selfId: selfId ?? null,
	problem: rules.nameProblem(ruleNodes, kind, parentId, name, selfId)
}));

const moves = [
	['missing', null],
	['work', 'work'],
	['work', 'acme'],
	['clients', 'acme'],
	['clients', 'gone'],
	['clients', 'label-root'],
	['clients', 'home'],
	['clients', null],
	['root-clients', 'work'],
	['acme', null],
	['stack', 'd14'],
	['stack', 'd13'],
	['stack-child', 'd14'],
	['stack-grandchild', 'd15'],
	['stack-grandchild', 'd16'],
	['label-clients', 'label-root'],
	['label-clients', null],
	['d2', 'd16']
].map(([id, parentId]) => ({ id, parentId, problem: rules.moveProblem(ruleNodes, id, parentId) }));

const ambiguousSets = [
	['Work', 'work', 'Home'],
	['Émile', 'Émile', 'émile'],
	[' a', 'a ', 'A'],
	['One', 'Two'],
	['ß', 'ss', 'SS']
];

write('rules.json', {
	maxName: rules.MAX_COLLECTION_NAME,
	maxDepth: rules.MAX_COLLECTION_DEPTH,
	nodes: ruleNodes,
	fold: ['  Work  ', 'Émile', 'ÉMILE', 'İstanbul', 'ß', '﻿x﻿', '\u0085x'].map((name) => ({
		name,
		folded: rules.foldName(name)
	})),
	names,
	levels: ruleNodes.map((n) => ({ id: n.id, level: rules.levelOf(ruleNodes, n.id), height: rules.heightOf(ruleNodes, n.id) })),
	moves,
	ambiguous: ambiguousSets.map((list) => ({
		names: list,
		folded: [...rules.ambiguousNames(list.map((name) => ({ name })))].sort()
	}))
});

const metas = [
	{ name: 'Clients', color: 'pine' },
	{ name: 'Clients', color: 'pine', favorite: false },
	{ name: 'Clients', color: 'pine', favorite: true },
	{ name: 'Receipts', color: null },
	{ name: 'Receipts', color: null, favorite: true },
	{ name: 'Ünïcødé "quoted" \\ /slash 🙂  ', color: 'brass' }
];

const sealed = [];
for (const meta of metas) {
	const out = await seal.sealCollectionMeta('acct', meta);
	sealed.push({ meta, plaintext: Buffer.from(out.sealedMeta, 'base64').toString('utf8'), ...out });
}

const plaintexts = [
	'{"n":"Clients","c":"pine"}',
	'{"n":"Clients","c":"pine","f":true}',
	'{"n":"Clients","c":"pine","f":false}',
	'{"n":"Clients","c":"pine","f":"true"}',
	'{"n":"Clients","c":"pine","f":1}',
	'{"n":"Clients"}',
	'{"n":"Clients","c":null}',
	'{"n":"Clients","c":7}',
	'{"n":"Clients","c":{"x":1}}',
	'{"n":"  Clients  ","c":"pine"}',
	'{"n":"  ","c":"pine"}',
	'{"n":"","c":"pine"}',
	'{"n":"\\uFEFF","c":"pine"}',
	'{"n":"\\u0085","c":"pine"}',
	'{"n":7,"c":"pine"}',
	'{"n":null}',
	'{"c":"pine"}',
	'{}',
	'[]',
	'"Clients"',
	'null',
	'nope',
	'{"n":"Clients","n":"Other"}',
	'{"n":"Clients","extra":true}',
	' {"n":"Spaced"} '
];

const opened = [];
for (const plaintext of plaintexts) {
	const meta = await seal.openCollectionMeta('acct', Buffer.from(plaintext, 'utf8').toString('base64'));
	opened.push({ plaintext, meta });
}

const base64 = [];
for (const value of ['not base64!', '', 'e30', 'e30=']) {
	base64.push({ sealedMeta: value, meta: await seal.openCollectionMeta('acct', value) });
}

write('seal.json', { version: seal.COLLECTION_META_VERSION, sealed, opened, base64 });
