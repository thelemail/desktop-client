import { readFileSync, writeFileSync } from 'node:fs';
import { core, setLocale, setMailLocale } from './core-loader.mjs';

const locales = ['en', 'de', 'fr', 'pt'];
const catalogs = Object.fromEntries(
	locales.map((l) => [l, JSON.parse(readFileSync(new URL(`../../web-client/packages/core/messages/${l}.json`, import.meta.url), 'utf8'))])
);
globalThis.__m = new Proxy(
	{},
	{ get: (_, key) => (args = {}) => catalogs[globalThis.__i18n.locale][key].replace(/\{(\w+)\}/g, (_, name) => String(args[name])) }
);

const { formatClock, formatWeekday, formatDateShort, formatDateLong, formatRowTime, formatWhenLong, formatWhenShort, formatEventWhen } =
	await import(core + 'mail/data.ts');

const zones = ['UTC', 'Europe/Berlin', 'America/New_York', 'Asia/Kolkata', 'Pacific/Chatham'];
const dateFormats = ['dmy', 'mdy', 'iso'];
const timeFormats = ['24', '12'];

const utc = (y, mo, d, h = 0, mi = 0, s = 0) => Date.UTC(y, mo - 1, d, h, mi, s);
const instants = [
	...Array.from({ length: 12 }, (_, i) => utc(2026, i + 1, 2 * i + 1, 13, 5)),
	...Array.from({ length: 7 }, (_, i) => utc(2026, 6, 7 + i, 9, 30)),
	utc(2026, 1, 1, 0, 0),
	utc(2026, 1, 1, 12, 0),
	utc(2026, 3, 29, 0, 30),
	utc(2026, 3, 29, 1, 30),
	utc(2026, 11, 1, 5, 30),
	utc(2026, 11, 1, 6, 30),
	utc(2026, 12, 31, 23, 30),
	utc(2026, 7, 4, 0, 59),
	utc(2026, 7, 4, 11, 59),
	utc(2026, 7, 4, 12, 1),
	utc(1999, 2, 28, 23, 59),
	utc(2000, 2, 29, 12, 0),
	utc(1969, 12, 31, 23, 59, 59),
	utc(2038, 1, 19, 3, 14, 7)
];

const HOUR = 3600 * 1000;
const DAY = 24 * HOUR;
const nows = [utc(2026, 11, 28, 15, 0), utc(2026, 11, 29, 0, 30), utc(2026, 1, 1, 0, 15)];
const offsets = [0, 2 * HOUR, 14 * HOUR, 20 * HOUR, DAY, 3 * DAY, 6 * DAY - 1, 6 * DAY, 6 * DAY + 1, 30 * DAY, -HOUR, -2 * DAY, 365 * DAY, 364 * DAY + 22 * HOUR];

const pairs = nows.flatMap((now) => offsets.map((offset) => [now - offset, now]));

const formats = [];
const rows = [];
for (const locale of locales) {
	setLocale(locale);
	for (const zone of zones) {
		for (const epoch of instants) {
			const out = { locale, zone, epoch };
			for (const timeFormat of timeFormats) {
				setMailLocale('dmy', timeFormat, zone);
				out[`clock${timeFormat}`] = formatClock(new Date(epoch));
			}
			out.weekday = formatWeekday(new Date(epoch));
			out.weekdayLong = formatWeekday(new Date(epoch), true);
			for (const timeFormat of timeFormats) {
				setMailLocale('dmy', timeFormat, zone);
				out[`event${timeFormat}`] = formatEventWhen(new Date(epoch));
			}
			for (const dateFormat of dateFormats) {
				setMailLocale(dateFormat, '24', zone);
				out[`short_${dateFormat}`] = formatDateShort(new Date(epoch));
				out[`long_${dateFormat}`] = formatDateLong(new Date(epoch));
			}
			formats.push(out);
		}
		for (const dateFormat of dateFormats) {
			for (const timeFormat of timeFormats) {
				setMailLocale(dateFormat, timeFormat, zone);
				const run = (f) => pairs.map(([epoch, now]) => f(new Date(epoch), new Date(now)));
				rows.push({
					locale,
					zone,
					dateFormat,
					timeFormat,
					outputs: run(formatRowTime),
					whenLong: run(formatWhenLong),
					whenShort: run(formatWhenShort)
				});
			}
		}
	}
}

const out = new URL('../../fixtures/i18n/dates.json', import.meta.url);
writeFileSync(out, JSON.stringify({ icu: process.versions.icu, cldr: process.versions.cldr, formats, pairs, rows }) + '\n');
console.log(`wrote ${formats.length} formats and ${rows.length * pairs.length} row times`);
