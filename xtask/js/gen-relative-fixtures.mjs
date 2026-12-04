import { writeFileSync } from 'node:fs';

const tags = { en: 'en', de: 'de', fr: 'fr', pt: 'pt-PT' };
const values = [...Array.from({ length: 121 }, (_, i) => i - 60), -1500, -1000, 1000, 1500, -12345, 12345];

const cases = {};
for (const [locale, tag] of Object.entries(tags)) {
	const rtf = new Intl.RelativeTimeFormat(tag, { numeric: 'auto' });
	cases[locale] = {};
	for (const unit of ['minute', 'hour', 'day']) {
		cases[locale][unit] = values.map((v) => [v, rtf.format(v, unit)]);
	}
}

const out = new URL('../../fixtures/i18n/relative.json', import.meta.url);
writeFileSync(out, JSON.stringify({ icu: process.versions.icu, cases }, null, '\t') + '\n');
console.log(`wrote ${values.length} values for ${Object.keys(tags).length} locales`);
