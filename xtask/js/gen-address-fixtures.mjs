import './core-loader.mjs';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';

const messages = JSON.parse(
	readFileSync(new URL('../../web-client/packages/core/messages/en.json', import.meta.url), 'utf8')
);
const plural = new Intl.PluralRules('en');
const fill = (text, args) => text.replace(/\{(\w+)\}/g, (_, k) => String(args?.[k] ?? ''));
globalThis.__m = new Proxy(
	{},
	{
		get: (_, key) => (args) => {
			const entry = messages[key];
			if (typeof entry === 'string') return fill(entry, args);
			const variant = entry[0];
			const [selector] = variant.selectors;
			const input = variant.declarations
				.map((d) => d.match(/^local (\w+) = (\w+): plural$/))
				.find((d) => d && d[1] === selector)[2];
			const category = plural.select(Number(args[input]));
			const text = variant.match[`${selector}=${category}`] ?? variant.match[`${selector}=*`];
			return fill(text, args);
		}
	}
);

const model = await import('../../web-client/packages/core/src/settings/addressModel.ts');
const steps = await import('../../web-client/packages/core/src/settings/domains/steps.ts');
const { isValidLocalPart } = await import('../../web-client/packages/core/src/settings/localPart.ts');

const ME = 'acct-me';
const OTHER = 'acct-other';
const STRANGER = 'acct-stranger';
const AT = '2026-09-01T00:00:00Z';

const domain = (id, name, over = {}) => ({
	id,
	workspaceId: 'ws',
	domain: name,
	status: 'active',
	addressCount: 2,
	ownershipVerifiedAt: AT,
	dkimVerifiedAt: AT,
	spfVerifiedAt: AT,
	dmarcVerifiedAt: AT,
	mxVerifiedAt: AT,
	createdAt: AT,
	updatedAt: AT,
	...over
});

const domains = [
	domain('dom-live', 'abbaye.example'),
	domain('dom-dormant', 'dormant.example', { dormantAt: AT }),
	domain('dom-sending', 'sending.example', { dkimVerifiedAt: null }),
	domain('dom-lapsing', 'lapsing.example', { ownershipMissingSince: AT }),
	domain('dom-routing', 'routing.example', { mxVerifiedAt: null, addressCount: 0 }),
	domain('dom-pending', 'pending.example', {
		status: 'pending',
		ownershipVerifiedAt: null,
		dkimVerifiedAt: null,
		spfVerifiedAt: null,
		dmarcVerifiedAt: null,
		mxVerifiedAt: null,
		addressCount: 0
	}),
	domain('dom-check', 'check.example', {
		mxVerifiedAt: null,
		check: { stage: 'routing', state: 'running', startedAt: AT, deadlineAt: AT, attempts: 1 }
	}),
	domain('dom-expired', 'expired.example', {
		mxVerifiedAt: null,
		check: { stage: 'sending', state: 'expired', startedAt: AT, deadlineAt: AT, attempts: 3 }
	}),
	domain('dom-failed', 'failed.example', { status: 'failed', mxVerifiedAt: null, dkimVerifiedAt: null, addressCount: 0 }),
	domain('dom-owned', 'owned.example', { dkimVerifiedAt: null, addressCount: 0 }),
	domain('dom-ready', 'ready.example', { mxVerifiedAt: null, addressCount: 0 }),
	domain('dom-noreceive', 'noreceive.example', { mxVerifiedAt: null, dkimVerifiedAt: null })
];

const address = (id, email, over = {}) => ({
	id,
	accountId: ME,
	email,
	localPart: email.split('@')[0],
	customDomainId: null,
	name: null,
	isPrimary: false,
	createdAt: AT,
	updatedAt: AT,
	...over
});

const addresses = [
	address('a-primary', 'zoe@thelemail.com', { isPrimary: true }),
	address('a-temail', 'zoe@temail.org'),
	address('a-abuse', 'abuse@temail.org'),
	address('a-named', 'named@thelemail.com', { name: 'Zoe Named' }),
	address('a-own-alias', 'hello@abbaye.example', { customDomainId: 'dom-live' }),
	address('a-own-primary', 'zoe@abbaye.example', { customDomainId: 'dom-live', isPrimary: true }),
	address('a-other-alias', 'panurge@abbaye.example', { customDomainId: 'dom-live', accountId: OTHER }),
	address('a-stranger', 'who@abbaye.example', { customDomainId: 'dom-live', accountId: STRANGER }),
	address('a-dormant', 'a@dormant.example', { customDomainId: 'dom-dormant', suspended: true }),
	address('a-suspended', 'b@abbaye.example', { customDomainId: 'dom-live', suspended: true }),
	address('a-sending', 'c@sending.example', { customDomainId: 'dom-sending' }),
	address('a-lapsing', 'd@lapsing.example', { customDomainId: 'dom-lapsing' }),
	address('a-missing', 'e@gone.example', { customDomainId: 'dom-gone' }),
	address('a-shared', 'support@abbaye.example', { customDomainId: 'dom-live', shared: true, sharedAliasId: 'al-1' }),
	address('a-shared-by-address', 'team@abbaye.example', { customDomainId: 'dom-live' }),
	address('a-shared-unknown', 'ghost@abbaye.example', { customDomainId: 'dom-live', shared: true, sharedAliasId: 'al-missing' }),
	address('a-shared-platform', 'family@thelemail.com', { shared: true, sharedAliasId: 'al-3' }),
	address('a-routing', 'f@routing.example', { customDomainId: 'dom-routing' })
];

const sharedAlias = (id, addressId, email, over = {}) => ({
	id,
	workspaceId: 'ws',
	addressId,
	customDomainId: 'dom-live',
	email,
	localPart: email.split('@')[0],
	name: '',
	keyVersion: 1,
	aliasPublicKeyArmored: '',
	keyAlgorithm: 'openpgp-ed25519',
	memberCount: 0,
	rotationRequired: false,
	members: [],
	createdAt: AT,
	updatedAt: AT,
	...over
});

const aliasMember = (accountId, email, fullName) => ({ accountId, email, fullName, canSend: true, grantedKeyVersion: 1 });

const sharedAliases = [
	sharedAlias('al-1', 'a-shared', 'support@abbaye.example', {
		name: 'Support',
		rotationRequired: true,
		members: [aliasMember(ME, 'zoe@abbaye.example', 'Zoe'), aliasMember(OTHER, 'panurge@abbaye.example', '')]
	}),
	sharedAlias('al-2', 'a-shared-by-address', 'team@abbaye.example', {
		members: [aliasMember(OTHER, 'panurge@abbaye.example', 'Panurge')]
	}),
	sharedAlias('al-3', 'a-shared-platform', 'family@thelemail.com', {
		customDomainId: null,
		name: 'Family',
		members: [aliasMember(ME, 'zoe@thelemail.com', 'Zoe')]
	})
];

const member = (accountId, email, fullName, role = 'member') => ({
	workspaceId: 'ws',
	accountId,
	email,
	fullName,
	role,
	joinedAt: AT
});

const members = [member(ME, 'zoe@thelemail.com', 'Zoe Calloway', 'owner'), member(OTHER, 'panurge@abbaye.example', '')];

const signing = (id, over = {}) => ({
	id,
	addressId: '',
	address: '',
	label: id,
	signerFingerprint: 'ab'.repeat(32),
	keyAlgorithm: 'ed25519',
	publicKeyArmored: '',
	notBefore: AT,
	notAfter: '2027-09-01T00:00:00Z',
	createdAt: AT,
	...over
});

const forwarding = (label, state, over = {}) => ({
	id: `rd-${label}`,
	addressId: '',
	address: '',
	label,
	destination: `${label.toLowerCase()}@helpdesk.example`,
	mode: 'encrypted',
	state,
	notBefore: AT,
	createdAt: AT,
	recent: [],
	...over
});

const delegations = {
	'a-own-alias': [signing('Billing'), signing('Old', { revokedAt: AT }), signing('Receipts', { notAfter: '2026-01-01T00:00:00Z' })],
	'a-own-primary': [signing('Gone', { revokedAt: AT })]
};

const forwardings = {
	'a-own-alias': [
		forwarding('Helpdesk', 'active'),
		forwarding('Archive', 'paused', { mode: 'plain' }),
		forwarding('Crm', 'pending_verification'),
		forwarding('Ledger', 'pending_verification'),
		forwarding('Retired', 'revoked')
	],
	'a-own-primary': [forwarding('Inbox', 'pending_verification')],
	'a-shared': [forwarding('Desk', 'active')]
};

const contexts = [
	{ name: 'manager', accountId: ME, manage: true, fullName: 'Zoe Calloway', members, sharedAliases },
	{ name: 'member', accountId: ME, manage: false, fullName: null, members, sharedAliases: sharedAliases.slice(2) },
	{ name: 'other', accountId: OTHER, manage: true, fullName: 'Panurge', members: [], sharedAliases }
].map((c) => ({
	...c,
	domains,
	platformDomains: ['temail.org', 'thelemail.com'],
	delegationsFor: (id) => delegations[id] ?? [],
	forwardingFor: (id) => forwardings[id] ?? []
}));

const plain = ({ name, delegationsFor, forwardingFor, ...rest }) => ({ ...rest, delegations, forwardings });

const contextCases = contexts.map((ctx) => {
	const rows = addresses.map((a) => model.buildRow(ctx, a));
	return {
		name: ctx.name,
		context: plain(ctx),
		rows: rows.map((row) => ({
			row,
			lede: model.ledeFor(ctx, row),
			setupBlockedNote: model.setupBlockedNote(row),
			primaryBlock: model.primaryBlock(row),
			primaryBlockNote: model.primaryBlockNote(model.primaryBlock(row), row.domain)
		})),
		groups: model.groupByDomain(ctx, rows)
	};
});

const health = addresses.map((a) => ({ address: a.id, health: model.addressHealth(a, domains) }));

const domainCases = domains.map((d) => ({
	id: d.id,
	canSend: steps.canSend(d),
	usable: steps.usable(d),
	inboundLive: steps.inboundLive(d),
	ownershipLapsing: steps.ownershipLapsing(d),
	resumeStep: steps.resumeStep(d),
	badge: steps.domainBadge(d)
}));

const codes = [null, 'free', 'free_family', 'personal', 'personal_plus', 'family', 'family_plus', 'team', 'business'];
const plans = codes.flatMap((code) =>
	[false, true].map((used) => ({ code, used, note: model.planNote(code, used, 'thelemail.com') }))
);

const initials = [
	['Zoe Calloway', 'zoe@thelemail.com'],
	['', 'zoe.calloway@thelemail.com'],
	['', 'zoe@thelemail.com'],
	['  ', 'x'],
	['Émile', ''],
	['', ''],
	['a', '']
].map(([fullName, email]) => ({ fullName, email, initials: model.initialsOf(fullName, email) }));

const localParts = ['support', 'a', 'a.b', 'a-b_c', '.a', 'a.', '-a', 'a b', ' padded ', 'ÜBER', 'x'.repeat(64), '', 'A1'].map(
	(value) => ({ value, valid: isValidLocalPart(value) })
);

const lists = ['en', 'de', 'fr', 'pt-PT'].flatMap((tag) =>
	['conjunction', 'disjunction'].flatMap((type) =>
		[[], ['a'], ['a', 'b'], ['a', 'b', 'c'], ['a', 'b', 'c', 'd']].map((items) => ({
			tag,
			type,
			items,
			text: new Intl.ListFormat(tag, { type }).format(items)
		}))
	)
);

const dir = new URL('../../fixtures/addresses/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('cases.json', dir),
	JSON.stringify({ domains, addresses, contexts: contextCases, health, domainCases, plans, initials, localParts }, null, '\t') + '\n'
);
writeFileSync(new URL('../../fixtures/i18n/lists.json', import.meta.url), JSON.stringify(lists, null, '\t') + '\n');
console.log(`wrote ${contextCases.length} contexts, ${addresses.length} addresses, ${lists.length} lists`);
