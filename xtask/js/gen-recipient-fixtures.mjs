import { mkdirSync, writeFileSync } from 'node:fs';
import { core } from './core-loader.mjs';

const { chipsFromInput } = await import(core + 'mail/data.ts');
const { insideMailbox } = await import(core + 'mail/address.ts');
const { isEmail } = await import(core + 'email.ts');

const dir = new URL('../../fixtures/compose/', import.meta.url);
mkdirSync(dir, { recursive: true });

const contacts = [
	{ name: 'Ada Calloway', email: 'ada@thelemail.test', init: 'AC', bg: '', fg: '' },
	{ name: 'bram@calloway.test', email: 'Bram@Calloway.test', init: 'B', bg: '', fg: '' }
];

const inputs = [
	'',
	'   ',
	'ada@thelemail.test',
	'ADA@thelemail.test',
	'bram@calloway.test, cleo@calloway.test',
	'"Calloway, Dora" <dora@calloway.test>; eli@calloway.test',
	'Finn <finn@calloway.test>',
	'not an address',
	'gwen@',
	'hal@calloway',
	'ivy@calloway.test\njon@calloway.test',
	'<kit@calloway.test>',
	'"Lee \\"Q\\" Calloway" <lee@calloway.test>',
	'mo@calloway.test,,  ,nia@calloway.test',
	'  ola@calloway.test  ',
	'pat@calloway.test\r\n rest'
];

const chips = inputs.map((input) => ({
	input,
	chips: chipsFromInput(input, contacts).map((c) => ({
		name: c.name,
		email: c.email,
		valid: c.valid,
		known: contacts.some((k) => k.email.toLowerCase() === c.email.toLowerCase())
	}))
}));

const mailbox = ['', 'a', '"Calloway', '"Calloway, D"', 'Dora <dora', 'Dora <dora@x>', '"a\\"b', '"a\\"b"'].map((value) => ({
	value,
	inside: insideMailbox(value)
}));

const emails = [
	'a@b.c',
	' a@b.c ',
	'a@b',
	'a@.b.c',
	'a@b.',
	'@b.c',
	'a b@c.d',
	'a@b@c.d',
	'a@b.c.d',
	'ä@ü.de',
	'a@b.c '
].map((value) => ({ value, valid: isEmail(value) }));

const contactsOut = contacts.map(({ name, email }) => ({ name, email }));
writeFileSync(
	new URL('recipients.json', dir),
	JSON.stringify({ contacts: contactsOut, chips, mailbox, emails }, null, '\t') + '\n'
);
console.log('wrote recipient vectors');
