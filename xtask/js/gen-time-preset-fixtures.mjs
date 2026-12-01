import { mkdirSync, writeFileSync } from 'node:fs';
import { core, setMailLocale } from './core-loader.mjs';

const { snoozePresets, schedulePresets, snoozeBounds, scheduleBounds, validateWhen } = await import(
	core + 'mail/timePresets.ts'
);

const zones = ['UTC', 'Europe/Lisbon', 'Europe/Berlin', 'America/New_York', 'Asia/Kolkata', 'Pacific/Chatham'];

const utc = (y, mo, d, h = 0, mi = 0, s = 0) => Date.UTC(y, mo - 1, d, h, mi, s);
const MINUTE = 60 * 1000;
const DAY = 24 * 60 * MINUTE;

const nows = [
	...Array.from({ length: 7 }, (_, i) => utc(2026, 6, 7 + i, 9, 30)),
	...Array.from({ length: 7 }, (_, i) => utc(2026, 6, 7 + i, 17, 59, 30)),
	...Array.from({ length: 7 }, (_, i) => utc(2026, 6, 7 + i, 23, 45)),
	utc(2026, 3, 28, 23, 30),
	utc(2026, 3, 29, 0, 30),
	utc(2026, 10, 24, 23, 30),
	utc(2026, 10, 25, 1, 30),
	utc(2026, 3, 7, 6, 0),
	utc(2026, 11, 1, 5, 30),
	utc(2026, 12, 31, 22, 0),
	utc(2028, 2, 28, 12, 0)
];

const offsets = [-MINUTE, 0, 30 * 1000, MINUTE - 1, MINUTE, MINUTE + 1, 2 * MINUTE - 1, 2 * MINUTE, DAY, 30 * DAY, 30 * DAY + 1, 365 * DAY, 365 * DAY + 1];

const presetsOut = [];
const validations = [];
for (const zone of zones) {
	setMailLocale('dmy', '24', zone);
	for (const now of nows) {
		const snooze = snoozePresets(new Date(now)).map((p) => ({ id: p.id, when: p.when.getTime() }));
		const schedule = schedulePresets(new Date(now)).map((p) => ({ id: p.id, when: p.when.getTime() }));
		presetsOut.push({ zone, now, snooze, schedule });
	}
}
for (const now of nows.slice(0, 3)) {
	for (const offset of offsets) {
		const when = new Date(now + offset);
		validations.push({
			now,
			when: now + offset,
			snooze: validateWhen(when, snoozeBounds(new Date(now))),
			schedule: validateWhen(when, scheduleBounds(new Date(now)))
		});
	}
}

const dir = new URL('../../fixtures/mail/', import.meta.url);
mkdirSync(dir, { recursive: true });
writeFileSync(new URL('time_presets.json', dir), JSON.stringify({ presets: presetsOut, validations }) + '\n');
console.log(`wrote ${presetsOut.length} preset cases and ${validations.length} validations`);
