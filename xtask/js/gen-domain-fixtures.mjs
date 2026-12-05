import './core-loader.mjs';
import { readFileSync, writeFileSync } from 'node:fs';

const messages = JSON.parse(
	readFileSync(new URL('../../web-client/packages/core/messages/en.json', import.meta.url), 'utf8')
);
globalThis.__m = new Proxy({}, { get: (_, key) => () => messages[key] });

const steps = await import('../../web-client/packages/core/src/settings/domains/steps.ts');
const { domainFromInput } = await import('../../web-client/packages/core/src/settings/domains/input.ts');

const NOW = Date.parse('2026-09-22T12:00:00Z');
const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const iso = (offset) => new Date(NOW + offset).toISOString().replace(/\.\d{3}Z$/, 'Z');
const at = iso(-2 * DAY);

const domain = (over = {}) => ({
	id: 'd1',
	workspaceId: 'w1',
	domain: 'calloway.test',
	status: 'pending',
	addressCount: 0,
	actionableStage: 'ownership',
	createdAt: at,
	updatedAt: at,
	...over
});

const withCheck = (d, stage, state, result = null) => {
	const running = state === 'running';
	return {
		...d,
		check: {
			stage,
			state,
			startedAt: running ? iso(-HOUR) : iso(-3 * DAY),
			deadlineAt: running ? iso(47 * HOUR) : iso(-DAY),
			attempts: 4,
			lastCheckedAt: running ? iso(-3 * MIN) : iso(-DAY),
			nextCheckAt: running ? iso(2 * MIN) : null,
			result
		}
	};
};

const sending = { dkimVerifiedAt: at, spfVerifiedAt: at, dmarcVerifiedAt: at };
const live = domain({ status: 'active', ownershipVerifiedAt: at, ...sending, mxVerifiedAt: at, addressCount: 2, actionableStage: null });
const ready = domain({ status: 'ready', ownershipVerifiedAt: at, ...sending, actionableStage: null });
const owned = domain({ status: 'owned', ownershipVerifiedAt: at, actionableStage: 'sending' });

const bases = {
	fresh: domain(),
	pendingWithProof: domain({ ownershipVerifiedAt: at }),
	pendingWithAddresses: domain({ addressCount: 1 }),
	pendingEverything: domain({ ownershipVerifiedAt: at, ...sending, mxVerifiedAt: at, addressCount: 3 }),
	owned,
	ownedWithAddresses: { ...owned, addressCount: 2 },
	ready,
	readyWithAddresses: { ...ready, addressCount: 2, actionableStage: 'routing' },
	live,
	liveWithoutAddresses: { ...live, addressCount: 0 },
	activeWithoutMx: { ...live, mxVerifiedAt: null },
	sendingLost: { ...live, status: 'failed', dkimVerifiedAt: null, actionableStage: 'sending' },
	mxLost: { ...live, status: 'failed', mxVerifiedAt: null, actionableStage: 'routing' },
	lapsing: { ...live, ownershipMissingSince: iso(-6 * HOUR), releaseAt: iso(42 * HOUR), actionableStage: 'ownership' },
	lapsingDormant: { ...live, ownershipMissingSince: iso(-6 * HOUR), releaseAt: iso(42 * HOUR), dormantAt: at, actionableStage: 'ownership' },
	pausedLive: { ...live, dormantAt: at, actionableStage: null },
	pausedOwned: { ...owned, dormantAt: at, actionableStage: null },
	unclaimedMissing: domain({ ownershipMissingSince: at }),
	failedEarly: domain({ status: 'failed', ownershipVerifiedAt: at, actionableStage: 'sending' })
};

const codes = [
	null,
	'ownership_missing',
	'ownership_mismatch',
	'ownership_wildcard',
	'claimed_elsewhere',
	'dkim_missing',
	'dkim_mismatch',
	'spf_missing',
	'spf_mismatch',
	'dmarc_missing',
	'mx_missing',
	'mx_mismatch',
	'dns_unavailable',
	'something_new'
];

const variants = [];
for (const [name, d] of Object.entries(bases)) {
	variants.push([name, d]);
	for (const stage of ['ownership', 'sending', 'routing']) {
		for (const state of ['running', 'expired']) {
			variants.push([`${name}+${stage}:${state}`, withCheck(d, stage, state, stage === 'sending' ? 'spf_mismatch' : null)]);
		}
	}
	variants.push([`${name}+lastError`, { ...d, lastError: 'dkim_missing' }]);
	variants.push([`${name}+dnsError`, { ...d, lastError: 'dns_unavailable' }]);
}

const STAGES = ['ownership', 'sending', 'routing'];
const cases = variants.map(([name, d]) => ({
	name,
	domain: d,
	ownershipVerified: steps.ownershipVerified(d),
	sendingVerified: steps.sendingVerified(d),
	routingVerified: steps.routingVerified(d),
	ownershipLapsing: steps.ownershipLapsing(d),
	ownershipProven: steps.ownershipProven(d),
	canSend: steps.canSend(d),
	inboundLive: steps.inboundLive(d),
	usable: steps.usable(d),
	isDormant: steps.isDormant(d),
	resumeStep: steps.resumeStep(d),
	checkRunning: steps.checkRunning(d),
	state: steps.domainState(d),
	badge: steps.domainBadge(d),
	steps: Object.fromEntries(
		steps.DOMAIN_STEPS.map((s) => [
			s,
			{
				complete: steps.stepComplete(d, s),
				reachable: steps.stepReachable(d, s),
				reachableStep: steps.reachableStep(d, s),
				running: steps.stepRunning(d, s)
			}
		])
	),
	stages: Object.fromEntries(
		STAGES.map((stage) => [
			stage,
			{
				state: steps.stageCheckState(d, stage),
				manager: steps.canRequestCheck(d, stage, true),
				member: steps.canRequestCheck(d, stage, false)
			}
		])
	),
	reasons: Object.fromEntries(codes.filter(Boolean).map((c) => [c, steps.reasonStands(d, c)]))
}));

const reasons = codes.map((c) => ({ code: c, stage: steps.reasonStage(c), message: steps.reasonMessage(c) }));

const order = steps.DOMAIN_STEPS.map((s) => ({ step: s, next: steps.nextStep(s), previous: steps.previousStep(s) }));

const rawInputs = [
	' https://Example.com/x ',
	'mail.example.co.uk.',
	'bücher.de',
	'BÜCHER.de',
	'localhost',
	'a@b.com',
	'example.com:25',
	'exa mple.com',
	'',
	'   ',
	'-a.com',
	'a..com',
	'example.com?x',
	'http://',
	'192.168.0.1',
	'[::1]',
	'0x7f.1',
	'calloway.test',
	'HTTP://Calloway.Test/path?q=1',
	'calloway.test/',
	'sub.domain.calloway.test',
	'a-b.calloway.test',
	'a_b.calloway.test',
	'xn--bcher-kva.de',
	'münchen.de',
	'例え.テスト',
	'ﬁ.com',
	'a.b',
	'a.123',
	'a.b1',
	'calloway.test#frag',
	'user@calloway.test',
	'calloway.test\t',
	'https://calloway.test:443',
	'calloway..test',
	'calloway.test..',
	`${'a'.repeat(63)}.test`,
	`${'a'.repeat(64)}.test`,
	'%41.test',
	'ex%2Eample.com',
	'ftp://calloway.test',
	'calloway.-test',
	'calloway.test-'
];
const inputs = rawInputs.map((raw) => [raw, domainFromInput(raw)]);

const out = new URL('../../fixtures/domains/cases.json', import.meta.url);
writeFileSync(out, JSON.stringify({ cases, reasons, order, inputs }, null, '\t') + '\n');
console.log(`wrote ${cases.length} domain cases and ${inputs.length} inputs`);
