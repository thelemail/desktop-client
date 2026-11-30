import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { buildRecoveryKitPdf } from '../../web-client/packages/core/src/recovery/kit-pdf.ts';

const messages = (locale) =>
	JSON.parse(
		readFileSync(new URL(`../../web-client/packages/core/messages/${locale}.json`, import.meta.url), 'utf8')
	);

const TAGS = { en: 'en', de: 'de', fr: 'fr', pt: 'pt-PT' };

const kitText = (m) => ({
	eyebrow: m.recovery_kit_eyebrow,
	title: m.recovery_kit_title,
	accountLabel: m.recovery_kit_account,
	createdLabel: m.recovery_kit_created,
	phraseHeading: m.recovery_kit_phrase_heading,
	sections: [
		{ heading: m.recovery_kit_what_heading, body: m.recovery_kit_what_body },
		{ heading: m.recovery_kit_keep_heading, body: m.recovery_kit_keep_body },
		{ heading: m.recovery_kit_new_heading, body: m.recovery_kit_new_body }
	],
	footer: m.recovery_kit_footer
});

const phrases = [
	'legal winner thank year wave sausage worth useful legal winner thank yellow',
	'abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about',
	'zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong'
];

const instants = [Date.UTC(2026, 10, 30, 12, 0), Date.UTC(2026, 0, 1, 0, 30), Date.UTC(2027, 4, 9, 23, 59)];
const zones = ['UTC', 'Europe/Berlin', 'America/New_York', 'Pacific/Chatham'];

const dates = [];
for (const locale of Object.keys(TAGS)) {
	for (const zone of zones) {
		for (const epoch of instants) {
			const created = new Intl.DateTimeFormat(TAGS[locale], { dateStyle: 'long', timeZone: zone }).format(
				new Date(epoch)
			);
			dates.push({ locale, zone, epoch, created });
		}
	}
}

const cases = [];
Object.keys(TAGS).forEach((locale, i) => {
	const text = kitText(messages(locale));
	const created = dates.find((d) => d.locale === locale && d.zone === 'UTC').created;
	const input = {
		words: phrases[i % phrases.length].split(' '),
		email: i === 3 ? 'joão.calloway+kit@thelemail.test' : 'nora.calloway@thelemail.test',
		created,
		text
	};
	cases.push({ name: locale, input, pdf: Buffer.from(buildRecoveryKitPdf(input)).toString('base64') });
});

const odd = {
	words: phrases[2].split(' '),
	email: 'ümlaut€😀@thelemail.test',
	created: '30 novembre 2026',
	text: {
		eyebrow: 'straße “quoted” — ok…',
		title: 'Ŝpecial ‘title’ ™',
		accountLabel: 'Account',
		createdLabel: 'A much longer created label',
		phraseHeading: 'Phrase',
		sections: [
			{ heading: 'One', body: '  leading   and\ttrailing spaces with a verylongwordthatcannotbebrokenanywhereatallbecauseitkeepsgoingandgoing ' },
			{ heading: 'Two', body: '' },
			{ heading: 'Three', body: 'Œuvre š ž Ÿ ƒ ˆ ˜ ‰ ‹ › • – ‚ „ † ‡ é' }
		],
		footer: 'Footer'
	}
};
cases.push({ name: 'odd', input: odd, pdf: Buffer.from(buildRecoveryKitPdf(odd)).toString('base64') });

const dir = new URL('../../fixtures/recovery/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(
	new URL('kit.json', dir),
	JSON.stringify({ icu: process.versions.icu, cldr: process.versions.cldr, dates, cases }, null, '\t') + '\n'
);
console.log(`wrote ${cases.length} kits and ${dates.length} dates`);
