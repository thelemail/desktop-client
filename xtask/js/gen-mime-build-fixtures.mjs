import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { core } from './web-client.mjs';

const {
	buildBodyEntity,
	buildMIME,
	composeMime
} = await import(core + 'mail/mime.ts');
const {
	insideMailbox,
	parseAddressList,
	parseMailbox,
	sanitizeDisplayName,
	splitAddressList
} = await import(core + 'mail/address.ts');

const dir = new URL('../../fixtures/mime-build/', import.meta.url);
rmSync(dir, { recursive: true, force: true });
mkdirSync(dir, { recursive: true });

let counter = 0;
crypto.randomUUID = () => {
	counter += 1;
	const n = counter.toString(16);
	return `${n.padStart(8, '0')}-0000-4000-8000-${n.padStart(12, '0')}`;
};

const enc = new TextEncoder();
const bytes = (n, seed) => Uint8Array.from({ length: n }, (_, i) => (i * 31 + seed) & 0xff);
const at = Date.UTC(2026, 11, 1, 9, 5, 7);

const base = {
	fromName: 'Ada Calloway',
	fromAddress: 'ada@thelemail.test',
	to: [{ display: 'Ben Calloway', address: 'ben@thelemail.test' }],
	subject: 'Lunch on Friday',
	body: 'Hi Ben,\nare we still on for Friday?\n\nAda',
	date: at,
	messageId: '2f1c7e0a-5b9d-4c3e-8a61-0d4f2b7e9c10',
	messageIdDomain: 'thelemail.test'
};

const longLine = 'word '.repeat(40) + 'end';
const longToken = 'x'.repeat(70);

const cases = {
	plain: base,
	'plain-empty': { ...base, subject: '', body: '' },
	'qp-edges': {
		...base,
		body: `${longLine}\r\ntrailing space \nequals = sign\ttab\t\nnon-ascii: café ünïcödé 😀\rold mac line\n${'é'.repeat(60)}`
	},
	'unicode-headers': {
		...base,
		fromName: 'Zoë Calloway-Ångström',
		to: [
			{ display: '山田 太郎', address: 'taro@thelemail.test' },
			{ display: 'Back\\slash "Quoted" Name', address: 'bs@thelemail.test' },
			{ display: '', address: 'bare@thelemail.test' }
		],
		subject: `Résumé 😀 ${longToken} plain tail`
	},
	'long-recipient-list': {
		...base,
		to: Array.from({ length: 6 }, (_, i) => ({
			display: `Person Number ${i}`,
			address: `person.number.${i}@thelemail.test`
		})),
		cc: [{ display: 'Carla', address: 'carla@thelemail.test' }],
		bcc: [{ display: 'Hidden One', address: 'hidden@thelemail.test' }],
		replyTo: { display: 'Team Desk', address: 'desk@thelemail.test' }
	},
	'hostile-headers': {
		...base,
		fromName: 'Evil\r\nBcc: victim@example.com',
		fromAddress: 'ada@thelemail.test>, <x@y',
		to: [{ display: 'Name Line', address: 'ben@the lemail.test;' }],
		subject: 'Hi\r\nX-Injected: 1',
		inReplyTo: '<abc def@host>\r\n',
		references: ['<one@host>', '', 'two@host', '<thr\u0085ee@host>']
	},
	'long-display-name': {
		...base,
		fromName: 'N'.repeat(198) + '😀😀',
		to: [{ display: 'é'.repeat(250), address: 'ben@thelemail.test' }]
	},
	reply: {
		...base,
		subject: 'Re: Lunch on Friday',
		inReplyTo: 'parent-1@thelemail.test',
		references: Array.from({ length: 9 }, (_, i) => `ref-${i}-0123456789abcdef@thelemail.test`)
	},
	html: {
		...base,
		bodyHtml: '<p>Hi Ben,</p>\n<p>are we <b>still</b> on for Friday?</p>\r\n<p>Ada</p>'
	},
	'html-empty-string': { ...base, bodyHtml: '' },
	'html-related': {
		...base,
		bodyHtml: '<p>Logo below</p><img src="cid:sig-0@thelemail.local">',
		relatedParts: [
			{ contentId: 'sig-0@thelemail.local', contentType: 'image/png', bytes: bytes(300, 1) },
			{ contentId: '<empty@thelemail.local>', contentType: 'image/png', bytes: new Uint8Array(0) },
			{ contentId: 'sig-1@thelemail.local', contentType: 'image/svg+xml; charset="x"', bytes: bytes(10, 2) }
		]
	},
	attachments: {
		...base,
		bodyHtml: '<p>Files attached</p>',
		attachments: [
			{ filename: 'report.pdf', contentType: 'application/pdf', source: bytes(200, 3) },
			{ filename: 'empty.txt', contentType: 'text/plain', source: new Uint8Array(0) },
			{
				filename: 'rapport été 😀 with a rather long name that will need folding.txt',
				contentType: '',
				source: bytes(77, 4),
				disposition: 'inline',
				contentId: 'att-1@thelemail.local'
			},
			{ filename: 'a "quoted" \\ name.bin', contentType: 'application/x;evil=1', source: bytes(1, 5) }
		]
	},
	'attachments-related': {
		...base,
		bodyHtml: '<p>Both</p><img src="cid:sig-0@thelemail.local">',
		relatedParts: [{ contentId: 'sig-0@thelemail.local', contentType: 'image/gif', bytes: bytes(40, 6) }],
		attachments: [{ filename: 'notes.txt', contentType: 'text/plain', source: enc.encode('notes\n') }]
	},
	'plain-attachment': {
		...base,
		attachments: [{ filename: '', contentType: 'image/png', source: bytes(58, 7) }]
	},
	calendar: {
		...base,
		calendar: {
			method: 'request',
			ics: 'BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nSUMMARY:Lunch\nEND:VEVENT\nEND:VCALENDAR\n'
		}
	},
	'calendar-odd-method': {
		...base,
		bodyHtml: '<p>Invite</p>',
		calendar: { method: '!!', ics: 'BEGIN:VCALENDAR\r\nEND:VCALENDAR' }
	}
};

const issued = {
	date: 'Tue, 01 Dec 2026 09:05:09 +0000',
	messageId: '<srv-123@thelemail.test>',
	fromName: 'Ada "Q" Calloway',
	fromAddress: 'ada@thelemail.test',
	inReplyTo: '<parent-1@thelemail.test>',
	references: ['<a@x>', '', '<b@x>'],
	replyTo: 'desk@thelemail.test'
};
const issuedPlainName = { ...issued, fromName: 'Ada Calloway', replyTo: undefined, references: [] };

const toJson = (args) =>
	JSON.parse(
		JSON.stringify(args, (k, v) => {
			if (v instanceof Uint8Array) return { b64: Buffer.from(v).toString('base64') };
			return v;
		})
	);

const meta = {};
for (const [name, raw] of Object.entries(cases)) {
	const args = { ...raw, date: new Date(raw.date) };
	counter = 0;
	writeFileSync(new URL(`${name}.eml`, dir), buildMIME(args));
	counter = 0;
	writeFileSync(new URL(`${name}.entity`, dir), buildBodyEntity(args));
	const which = name === 'plain' ? issuedPlainName : issued;
	counter = 0;
	const blob = await composeMime(args, which);
	writeFileSync(new URL(`${name}.issued`, dir), new Uint8Array(await blob.arrayBuffer()));
	meta[name] = { args: toJson(raw), issued: which };
}
writeFileSync(new URL('meta.json', dir), JSON.stringify(meta, null, '\t') + '\n');
console.log(`wrote ${Object.keys(cases).length} cases`);

const addressInputs = [
	'Victor Hugo <victor@example.com>',
	'"Bob, Jr." <b@x.com>',
	'<a@x.com>',
	'  a@x.com  ',
	'"Vlad \\"V\\" Gorokhov\\\\" <v@x.com>',
	'Vlad "V" Gorokhov <v@x.com>',
	'"Vlad\r\nBcc: evil@x.com" <v@x.com>',
	'Victor Hugo\r\n <vlad@x.com>',
	'not an address',
	'Vlad <vlad@x.com',
	`"${'a'.repeat(400)}" <v@x.com>`,
	`${'é'.repeat(300)} <v@x.com>`,
	'Alice <a@x.com>, "Bob, Jr." <b@x.com>; c@x.com',
	'a@x.com\nb@x.com\r\n\tc@x.com',
	'"un, closed <a@x.com>',
	'<a@x.com, b@x.com>',
	'Name <>',
	'x <a<b@x.com>',
	'Tab\tName\u0085 <t@x.com\u0007>',
	'"" <e@x.com>',
	'"\\" <bs@x.com>',
	'Zoë\u2028Ångström <z@x.com>',
	',,;  ;\n',
	''
];
writeFileSync(
	new URL('address.json', dir),
	JSON.stringify(
		addressInputs.map((input) => ({
			input,
			mailbox: parseMailbox(input),
			split: splitAddressList(input),
			list: parseAddressList(input),
			inside: insideMailbox(input),
			display: sanitizeDisplayName(input)
		})),
		null,
		'\t'
	) + '\n'
);
