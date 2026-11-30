import { readFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { core } from './core-loader.mjs';

const read = (path) => JSON.parse(readFileSync(new URL(path, core), 'utf8'));

const vectors = read('interop/vectors/tlog.json');
const proofs = read('directory/tlog/fixtures/tlog-fixtures.json');
const chain = read('directory/tlog/fixtures/tlog-consistency-fixtures.json');

const { verifyTlogProof } = await import(core + 'directory/tlog/verify-tlog.ts');
const { exclusiveInTab } = await import(core + 'directory/tlog/state-idb.ts');
const { DirectoryVerificationError } = await import(core + 'directory/errors.ts');

const inputs = [
	...vectors.cases.map((c) => ({
		source: 'trust-vectors',
		name: c.name,
		nowUnix: vectors.nowUnix,
		policy: vectors.policy,
		label: c.address,
		statement: c.statement,
		proof: c.tlogProof,
		previous: c.previous,
		consistency: c.consistency
	})),
	...proofs.cases.map((c) => ({
		source: 'web-proofs',
		name: c.name,
		nowUnix: proofs.nowUnix,
		policy: c.policy,
		label: c.address,
		statement: c.statement,
		proof: c.tlogProof,
		previous: null,
		consistency: null
	})),
	...chain.cases.map((c) => ({
		source: 'web-consistency',
		name: c.name,
		nowUnix: chain.nowUnix,
		policy: chain.policy,
		label: c.label,
		statement: c.record,
		proof: c.proof,
		previous: c.previous,
		consistency: c.consistency
	}))
];

function memoryStore(origin, previous) {
	const states = new Map();
	if (previous) {
		states.set(origin, { origin, treeSize: previous.treeSize, rootHashB64: previous.rootHash, updatedAt: 0 });
	}
	return {
		async get(o) {
			return states.get(o) ?? null;
		},
		async put(state) {
			states.set(state.origin, state);
		},
		exclusive: exclusiveInTab
	};
}

const cases = [];
for (const input of inputs) {
	const store = memoryStore(input.policy.origin, input.previous);
	let outcome;
	try {
		const details = await verifyTlogProof(input.proof, new TextEncoder().encode(input.statement), input.label, input.policy, {
			nowMillis: input.nowUnix * 1000,
			store,
			consistency: input.consistency ?? undefined
		});
		outcome = { state: 'verified', ...details };
	} catch (e) {
		if (!(e instanceof DirectoryVerificationError)) throw e;
		outcome = { state: 'failed', code: e.code, details: e.details };
	}
	const after = await store.get(input.policy.origin);
	cases.push({
		...input,
		outcome,
		stored: after ? { treeSize: after.treeSize, rootHash: after.rootHashB64 } : null
	});
}

const out = new URL('../../fixtures/tlog/', import.meta.url);
mkdirSync(out, { recursive: true });
writeFileSync(new URL('outcomes.json', out), JSON.stringify({ cases }, null, '\t') + '\n');
console.log(`tlog: ${cases.length} cases`);
