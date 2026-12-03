import { spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';
import { fileURLToPath } from 'node:url';

if (!process.execArgv.includes('--experimental-transform-types')) {
	const run = spawnSync(process.execPath, ['--experimental-transform-types', '--no-warnings', fileURLToPath(import.meta.url)], { stdio: 'inherit' });
	process.exit(run.status ?? 1);
}

const { core } = await import('./core-loader.mjs');
const search = core + 'search/';

const WRAP = {
	'query/parse.test.ts': { 'query/index.ts': ['parseQuery'], 'query/classify.ts': ['meaningSplit'] },
	'sqlite/analysis.test.ts': {
		'sqlite/analysis.ts': ['asciiDomain', 'domainOf', 'filenameLiterals', 'hasUnsegmented', 'literals', 'normalize']
	},
	'sqlite/functions.test.ts': {
		'sqlite/functions.ts': ['bounded', 'compareCodePoints', 'editDistance', 'extension', 'significant'],
		'sqlite/suggest.ts': ['allowedEdits'],
		'sqlite/tokenizer.ts': ['nearWithin']
	},
	'sqlite/excerpt.test.ts': { 'sqlite/excerpt.ts': ['highlight'] }
};

const hooks = `
const search = ${JSON.stringify(search)};
const WRAP = ${JSON.stringify(WRAP)};
const mod = (code) => ({ url: 'data:text/javascript,' + encodeURIComponent(code), shortCircuit: true });
export async function resolve(specifier, context, next) {
	const parent = context.parentURL ?? '';
	if (specifier === 'vitest') {
		return mod('const v = globalThis.__vt; export const describe = v.describe, it = v.it, expect = v.expect, beforeAll = v.beforeAll, afterAll = v.afterAll, beforeEach = v.beforeEach, afterEach = v.afterEach, vi = v.vi;');
	}
	if (specifier === './harness' && parent.endsWith('differential.browser.test.ts')) {
		return mod('const h = globalThis.__harness; export const Harness = h.Harness, collect = h.collect, SNAPSHOT = h.SNAPSHOT;');
	}
	if (specifier === '../query' && parent.startsWith(search)) {
		return next(search + 'query/index.ts', context);
	}
	if (parent.startsWith(search) && parent.endsWith('.test.ts') && specifier.startsWith('.')) {
		const test = parent.slice(search.length);
		const resolved = await next(specifier, context);
		const target = resolved.url.startsWith(search) ? resolved.url.slice(search.length) : null;
		const names = target && WRAP[test] ? WRAP[test][target] : undefined;
		if (names) {
			const url = resolved.url;
			const body = names.map((n) => 'export const ' + n + ' = rec(' + JSON.stringify(n) + ', r.' + n + ');').join('\\n');
			return mod('import * as r from ' + JSON.stringify(url) + '; export * from ' + JSON.stringify(url) + '; const rec = (n, f) => (...a) => { const v = f(...a); globalThis.__calls.push({ file: ' + JSON.stringify(target) + ', fn: n, args: a, result: v }); return v; };\\n' + body);
		}
		return resolved;
	}
	return next(specifier, context);
}`;
register('data:text/javascript,' + encodeURIComponent(hooks));

const queue = [];
const chain = new Proxy(function () {}, {
	get: () => chain,
	apply: () => chain
});
const each = (register) => (cases) => (name, fn) => {
	for (const c of cases) register(name, () => (Array.isArray(c) ? fn(...c) : fn(c)));
};
const it = (name, fn) => {
	if (typeof fn === 'function') queue.push(fn);
};
it.each = each(it);
it.skip = () => {};
it.only = it;
const describe = (name, fn) => {
	if (typeof fn === 'function') fn();
};
describe.each = (cases) => (name, fn) => {
	for (const c of cases) fn(c);
};
describe.skip = () => {};
globalThis.__vt = {
	describe,
	it,
	expect: () => chain,
	beforeAll: (fn) => queue.push(fn),
	afterAll: () => {},
	beforeEach: () => {},
	afterEach: () => {},
	vi: chain
};
globalThis.__calls = [];

const SNAPSHOT = { now: Date.UTC(2026, 10, 13, 12), timeZone: 'Europe/Lisbon' };
const corpora = [];
const runs = [];
globalThis.__harness = {
	SNAPSHOT,
	Harness: class {
		async call(msg) {
			if (msg.op === 'putBatch') {
				corpora.push(msg.docs);
				this.corpus = corpora.length - 1;
			}
			return {};
		}
		async select() {
			return [];
		}
		terminate() {}
	},
	async collect(h, input, ctx, options) {
		runs.push({ corpus: h.corpus, input, ctx, options });
		return { summary: { matches: 0, groups: 0, incomplete: 0, excluded: 0 }, groups: [] };
	}
};

async function drain() {
	while (queue.length) await queue.shift()();
}

for (const test of [...Object.keys(WRAP), 'sqlite/differential.browser.test.ts']) {
	await import(search + test);
	await drain();
}

const { parseQuery } = await import(search + 'query/index.ts');
const { meaningSplit } = await import(search + 'query/classify.ts');
const { referenceSearch } = await import(search + 'sqlite/reference.ts');

const seen = new Set();
const unique = (list) =>
	list.filter((c) => {
		const key = JSON.stringify([c.file, c.fn, c.args]);
		if (seen.has(key)) return false;
		seen.add(key);
		return true;
	});

const recorded = unique(globalThis.__calls);
const parse = recorded
	.filter((c) => c.fn === 'parseQuery')
	.map((c) => ({ input: c.args[0], snapshot: c.args[1], result: c.result }));
const extra = [
	['from:alice@calloway.test flight "AB-1047" refund -label:personal after:2026-01-01', SNAPSHOT],
	['hotel invoice', SNAPSHOT],
	['budget is:unread', SNAPSHOT],
	['a OR b', SNAPSHOT],
	['"just a phrase"', SNAPSHOT]
];
const splits = extra.map(([input, snapshot]) => {
	const result = parseQuery(input, snapshot);
	return { input, snapshot, split: result.ok ? (meaningSplit(result.query.root) ?? null) : null };
});

const functions = recorded.filter((c) => c.fn !== 'parseQuery' && c.fn !== 'meaningSplit').map(({ fn, args, result }) => ({ fn, args, result }));

const sid = (s) => `${s.kind}:${s.sourceId}`;
const context = runs.length ? { ...runs[0].ctx, attachmentText: undefined } : null;
const cases = runs.map((r) => {
	const parsed = parseQuery(r.input, SNAPSHOT);
	const want = referenceSearch(corpora[r.corpus], parsed.query, r.ctx, r.options);
	return {
		corpus: r.corpus,
		input: r.input,
		attachmentText: r.ctx.attachmentText,
		sort: r.options.sort,
		group: r.options.group,
		strategy: r.options.strategy,
		matches: want.matches,
		incomplete: want.incomplete,
		excluded: want.excluded,
		groups: want.groups.map((g) => [g.key, g.matches, g.exact ? 1 : 0, g.score, g.sources.map(sid).join(' ')])
	};
});

const dir = new URL('../../fixtures/search/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(new URL('parse.json', dir), JSON.stringify({ cases: parse, splits }) + '\n');
writeFileSync(new URL('functions.json', dir), JSON.stringify({ calls: functions }) + '\n');
writeFileSync(new URL('differential.json', dir), JSON.stringify({ snapshot: SNAPSHOT, context, corpora, cases }) + '\n');
console.log(`wrote ${parse.length} parse cases, ${splits.length} splits, ${functions.length} function calls, ${cases.length} differential cases over ${corpora.length} corpora`);
