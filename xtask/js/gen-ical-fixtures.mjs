import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { core } from './core-loader.mjs';

process.env.TZ = 'UTC';

const require = createRequire(new URL('../../web-client/packages/core/package.json', import.meta.url));
const ICAL = require('ical.js');
const { parseInvitation } = await import(core + 'calendar/ics/fromMail.ts');
const { parseIcs } = await import(core + 'mail/render/icalParse.ts');
const { buildIcsReply } = await import(core + 'mail/calendar/buildIcsReply.ts');

const dir = new URL('../../fixtures/ical/', import.meta.url);
const now = new Date(Date.UTC(2026, 11, 3, 17, 45, 9));
const me = { email: 'bruno@thelemail.test', name: 'Bruno Calloway' };

function recur(rrule) {
	if (!rrule) return null;
	const r = ICAL.Recur.fromString(rrule);
	return {
		freq: r.freq,
		interval: r.interval,
		count: r.count ?? null,
		until: r.until ? r.until.toString().slice(0, 10) : null,
		byday: r.parts.BYDAY ?? []
	};
}

function masterIndex(text) {
	const events = new ICAL.Component(ICAL.parse(text)).getAllSubcomponents('vevent');
	const i = events.findIndex((e) => !e.hasProperty('recurrence-id'));
	return i < 0 ? 0 : i;
}

const cases = [];
for (const file of readdirSync(dir).filter((f) => f.endsWith('.ics')).sort()) {
	const text = readFileSync(new URL(file, dir), 'utf8');
	const inv = parseInvitation(text, [me.email]);
	const events = parseIcs(text.replace(/BEGIN:VALARM[\s\S]*?END:VALARM\r?\n/g, ''));
	const ev = events[masterIndex(text)];
	const replies = {};
	for (const status of ['accepted', 'tentative', 'declined']) {
		const out = buildIcsReply({ source: ev, myEmail: me.email, myName: me.name, status, now });
		replies[status] = { ics: out.ics, subjectPrefix: out.subjectPrefix };
	}
	cases.push({
		file,
		invitation: inv && {
			uid: inv.uid,
			method: inv.method,
			sequence: inv.sequence,
			summary: inv.summary,
			location: inv.location ?? null,
			start: inv.start ?? null,
			end: inv.end ?? null,
			rrule: recur(inv.rrule),
			organizer: inv.organizer ? { email: inv.organizer.email, name: inv.organizer.name ?? null } : null,
			attendees: inv.attendees.map((a) => ({ email: a.email, name: a.name ?? null, partstat: a.partstat, role: a.role })),
			cancelled: inv.cancelled
		},
		replies
	});
}

writeFileSync(new URL('cases.json', dir), JSON.stringify({ now: now.toISOString(), me, cases }, null, '\t') + '\n');
