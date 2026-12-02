import { mkdirSync, writeFileSync } from 'node:fs';
import { core } from './core-loader.mjs';

const { mergeReferences, replyThreadHeaders } = await import(core + 'mail/threading.ts');
const { strippedSubject, replySubject, forwardSubject } = await import(core + 'mail/subjects.ts');
const { sendIdentityOf, chooseFrom, fromNeedsChoice } = await import(core + 'mail/identities.ts');
const rr = await import(core + 'mail/replyRecipients.ts');
const fwd = await import(core + 'mail/forward.ts');

const dir = new URL('../../fixtures/compose/', import.meta.url);
mkdirSync(dir, { recursive: true });

const threading = [
	{ existing: undefined, parent: undefined },
	{ existing: [], parent: '<p@x>' },
	{ existing: ['<a@x>', '', '<b@x>', '<a@x>'], parent: '<b@x>' },
	{ existing: ['<a@x>'], parent: '' },
	{ existing: ['<a@x>', '<c@x>'], parent: '<d@x>' }
].map((c) => ({
	...c,
	merged: mergeReferences(c.existing, c.parent),
	headers: replyThreadHeaders({ seedId: 'seed-1', externalMessageId: c.parent || undefined, references: c.existing })
}));

const subjects = [
	'',
	'   ',
	'Lunch',
	'  Lunch  ',
	'Re: Lunch',
	'RE:Lunch',
	're:  Lunch',
	'Re: Lunch',
	'Fwd: Lunch',
	'FW: Lunch',
	'fw:Lunch',
	'Fwd:  Re: Lunch',
	'Re: Fwd: Lunch',
	'Ré: Lunch',
	'　Re: x　'
].map((s) => ({ input: s, stripped: strippedSubject(s), reply: replySubject(s), forward: forwardSubject(s) }));

const addresses = [
	{ id: 'a1', email: 'ada@thelemail.test', name: null, shared: false, isPrimary: true, sharedAliasId: null },
	{ id: 'a2', email: 'ada.work@thelemail.test', name: 'Ada at Work', shared: false, isPrimary: false, sharedAliasId: null },
	{ id: 'a3', email: 'team@thelemail.test', name: null, shared: true, isPrimary: false, sharedAliasId: 'al-1' },
	{ id: 'a4', email: 'desk@thelemail.test', name: 'Desk', shared: true, isPrimary: false, sharedAliasId: 'al-2' },
	{ id: 'a5', email: 'old@thelemail.test', name: null, shared: false, isPrimary: false, sharedAliasId: null }
];
const strip = (i) => ({ name: i.name, email: i.email, kind: i.kind, addressId: i.addressId, aliasId: i.aliasId ?? null });
const identityOf = addresses.flatMap((a) =>
	[null, 'Ada Calloway'].map((fullName) => ({ address: a, fullName, identity: strip(sendIdentityOf(a, fullName)) }))
);
const all = addresses.map((a) => sendIdentityOf(a, 'Ada Calloway'));
const optionSets = {
	all,
	noDefault: all.filter((i) => i.kind !== 'Default'),
	aliasesOnly: all.filter((i) => i.kind === 'Alias'),
	none: []
};
const choices = [];
for (const [set, options] of Object.entries(optionSets)) {
	for (const wanted of [null, '', '  ', 'ADA.WORK@thelemail.test ', 'gone@thelemail.test', 'team@thelemail.test']) {
		const choice = chooseFrom(options, wanted);
		for (const pinned of [null, '', ' Gone@thelemail.test', 'other@thelemail.test']) {
			for (const suspendedList of [[], ['gone@thelemail.test']]) {
				choices.push({
					set,
					wanted,
					pinned,
					suspended: suspendedList,
					identity: choice.identity ? strip(choice.identity) : null,
					unavailable: choice.unavailable,
					needsChoice: fromNeedsChoice(choice, pinned, (e) => suspendedList.includes(e))
				});
			}
		}
	}
}

const me = ['ada@thelemail.test', ' Ada.Work@thelemail.test '];
const r = (kind, display, address) => ({ kind, display, address });
const seeds = {
	simple: {
		sender: { display: 'Ben', address: 'ben@thelemail.test' },
		senderIsMe: false,
		recipients: [r('to', 'Ada', 'ada@thelemail.test')]
	},
	group: {
		sender: { display: 'Ben', address: 'Ben@thelemail.test' },
		senderIsMe: false,
		recipients: [
			r('to', 'Ada', 'ada+news@thelemail.test'),
			r('to', 'Carla', 'carla@thelemail.test'),
			r('to', 'Ben again', 'ben@thelemail.test'),
			r('cc', 'Dan', 'dan@thelemail.test'),
			r('cc', 'Carla cc', 'CARLA@thelemail.test'),
			r('cc', 'Me work', 'ada.work@thelemail.test'),
			r('bcc', 'Hidden', 'hidden@thelemail.test')
		]
	},
	replyTo: {
		sender: { display: 'List', address: 'list@lists.test' },
		senderIsMe: false,
		recipients: [r('to', 'Ada', 'ada@thelemail.test'), r('cc', 'Eve', 'eve@thelemail.test')],
		replyTo: [
			{ display: 'Discuss', address: 'discuss@lists.test', offsite: true },
			{ display: 'Discuss dup', address: 'DISCUSS@lists.test' },
			{ display: 'Me', address: 'ada@thelemail.test' }
		]
	},
	replyToSender: {
		sender: { display: 'Ben', address: 'ben@thelemail.test' },
		senderIsMe: false,
		recipients: [r('to', 'Ada', 'ada@thelemail.test')],
		replyTo: [{ display: 'Ben', address: ' BEN@thelemail.test' }]
	},
	fromMe: {
		sender: { display: 'Ada', address: 'ada@thelemail.test' },
		senderIsMe: false,
		recipients: [
			r('to', 'Ben', 'ben@thelemail.test'),
			r('to', 'Ben dup', 'ben@thelemail.test'),
			r('cc', 'Carla', 'carla@thelemail.test')
		],
		replyTo: [{ display: 'Ignored', address: 'ignored@thelemail.test' }]
	},
	flaggedMe: {
		sender: { display: '', address: '' },
		senderIsMe: true,
		recipients: [r('to', 'Ada', 'ada@thelemail.test'), r('cc', 'Ben', 'ben@thelemail.test')]
	},
	noSender: {
		sender: { display: '', address: '' },
		senderIsMe: false,
		recipients: [r('to', 'Ada', 'ada@thelemail.test'), r('to', '', '')]
	},
	onlyMe: {
		sender: { display: 'Ada', address: 'ada@thelemail.test' },
		senderIsMe: true,
		recipients: [r('to', 'Ada', 'ada@thelemail.test')]
	}
};
const party = (p) => ({ display: p.display, address: p.address });
const reply = [];
for (const [name, seed] of Object.entries(seeds)) {
	const mine = new Set(me);
	const targets = {};
	for (const mode of ['reply', 'all']) {
		const t = rr.replyTargets(seed, mode, mine);
		targets[mode] = { to: t.to.map(party), cc: t.cc.map(party) };
	}
	const effective = rr.effectiveReplyTo(seed, mine).map((p) => ({ ...party(p), offsite: p.offsite === true }));
	const start = { to: targets.reply.to.map((p) => p.address), cc: [], bcc: ['bcc@thelemail.test'] };
	const toAll = rr.switchReplyMode(start, 'all', seed, mine, [], (a) => a, (p) => p.address);
	const back = rr.switchReplyMode(
		{ to: toAll.to, cc: toAll.cc, bcc: start.bcc },
		'reply',
		seed,
		mine,
		toAll.added,
		(a) => a,
		(p) => p.address
	);
	const drops = {};
	for (const mode of ['reply', 'all']) {
		const lists = mode === 'reply' ? { to: start.to, cc: [] } : { to: toAll.to, cc: toAll.cc };
		const added = mode === 'reply' ? [] : toAll.added;
		const d = rr.dropReplyTo(lists, mode, seed, mine, added, (a) => a, (p) => p.address);
		drops[mode] = { to: d.to, cc: d.cc, added: d.added };
	}
	reply.push({ name, seed, targets, effective, start, toAll, back, drops });
}

const summaries = [
	{ replyTo: undefined, fromAddr: 'a@x' },
	{ replyTo: [], fromAddr: 'a@x' },
	{ replyTo: [{ display: '', address: 'A@x ' }], fromAddr: 'a@x' },
	{ replyTo: [{ display: '', address: 'b@x', offsite: true }], fromAddr: 'a@x', folder: 'spam' },
	{ replyTo: [{ display: '', address: 'b@x', offsite: true }, { display: '', address: 'a@x' }], fromAddr: 'a@x', folder: 'inbox' },
	{ replyTo: [{ display: '', address: 'b@x' }, { display: '', address: 'c@x' }], fromAddr: 'a@x' }
].map((entry) => ({ entry, summary: rr.replyToSummary(entry) }));

const msg = (over) => ({
	id: 'm1',
	direction: 'received',
	from: 'Ben Calloway',
	fromAddr: 'ben@thelemail.test',
	to: 'Ada',
	recipients: [],
	epoch: 1796115907000,
	subj: 'Plans',
	...over
});
const forwardMsgs = {
	received: msg({
		recipients: [
			r('to', 'Ada', 'ada@thelemail.test'),
			r('to', 'carla@thelemail.test', 'carla@thelemail.test'),
			r('cc', '', 'dan@thelemail.test'),
			r('bcc', 'Hidden', 'h@thelemail.test')
		]
	}),
	sent: msg({ direction: 'sent', recipients: [r('cc', 'Dan', 'dan@thelemail.test')] }),
	bare: msg({ to: 'Fallback To' })
};
const forwardSources = Object.entries(forwardMsgs).map(([name, m]) => {
	const s = fwd.forwardSource(m, 'Ada Calloway');
	return { name, msg: m, source: { ...s, ccLine: s.ccLine ?? null } };
});
const fallbacks = [
	{ body: undefined, prev: undefined },
	{ body: [], prev: '  preview text  ' },
	{ body: ['one', 'two'], prev: 'ignored' },
	{ body: [''], prev: ' p ' },
	{ body: ['  spaced  '], prev: '' }
].map((c) => ({ ...c, text: fwd.forwardFallbackText(msg({ body: c.body, prev: c.prev })) }));

const owned = new Map([
	['ada@thelemail.test', 'ada@thelemail.test'],
	['ada.work@thelemail.test', 'ada.work@thelemail.test']
]);
const ownAddress = (a) => owned.get(a.trim().toLowerCase()) ?? null;
const addressed = [
	{ name: 'delivered', msg: msg({ deliveredTo: 'Ada.Work@thelemail.test', recipients: [r('to', '', 'ada@thelemail.test')] }) },
	{
		name: 'thread-delivered',
		msg: msg({
			recipients: [r('to', '', 'ada@thelemail.test')],
			thread: [{ deliveredTo: 'ada.work@thelemail.test', recipients: [] }]
		})
	},
	{ name: 'from-me', msg: msg({ fromAddr: 'ada@thelemail.test', recipients: [r('to', '', 'ada.work@thelemail.test')] }) },
	{ name: 'recipient', msg: msg({ recipients: [r('to', '', 'x@y'), r('cc', '', 'ADA@thelemail.test')] }) },
	{
		name: 'thread-recipient',
		msg: msg({ recipients: [], thread: [{ recipients: [r('to', '', 'ada.work@thelemail.test')] }] })
	},
	{ name: 'none', msg: msg({ recipients: [r('to', '', 'x@y')] }) }
].map((c) => ({ ...c, identity: fwd.addressedIdentity(c.msg, ownAddress) }));

const out = {
	threading,
	subjects,
	identityOf,
	choices,
	me,
	reply,
	summaries,
	forwardSources,
	fallbacks,
	owned: [...owned.keys()],
	addressed
};
writeFileSync(new URL('vectors.json', dir), JSON.stringify(out, null, '\t') + '\n');
console.log('wrote compose vectors');
