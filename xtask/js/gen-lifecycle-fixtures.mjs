import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { core, setLocale } from './core-loader.mjs';

process.env.TZ = 'UTC';
const locales = ['en', 'de', 'fr', 'pt'];
const catalogs = Object.fromEntries(
	locales.map((l) => [l, JSON.parse(readFileSync(new URL(`../../web-client/packages/core/messages/${l}.json`, import.meta.url), 'utf8'))])
);
const fill = (text, args) => text.replace(/\{(\w+)\}/g, (_, k) => String(args?.[k] ?? ''));
globalThis.__m = new Proxy(
	{},
	{
		get: (_, key) => (args = {}) => {
			const entry = catalogs[globalThis.__i18n.locale][key];
			if (typeof entry === 'string') return fill(entry, args);
			const variant = entry[0];
			const [selector] = variant.selectors;
			const local = variant.declarations
				.map((d) => d.match(/^local (\w+) = (\w+): plural$/))
				.find((d) => d && d[1] === selector);
			const pick = local
				? new Intl.PluralRules(globalThis.__i18n.tag).select(Number(args[local[2]]))
				: String(args[selector]);
			const text = variant.match[`${selector}=${pick}`] ?? variant.match[`${selector}=*`];
			return fill(text, args);
		}
	}
);

const {
	parseDowngradePreview,
	sortImpact,
	groupsOf,
	canConfirm,
	entryPointVisible,
	targetPlanName,
	storeCancelRequired,
	scheduledLine,
	formatBytes,
	ineligibleMessage
} = await import(core + 'lifecycle/downgrade.ts');
const { daysBetween, ladderFor } = await import(core + 'lifecycle/dates.ts');

const dir = new URL('../../fixtures/lifecycle/', import.meta.url);
mkdirSync(dir, { recursive: true });

const finding = (capability, severity, extra = {}) => ({ capability, severity, title: `${capability} title`, summary: `${capability} summary`, ...extra });
const raws = [
	{},
	{ eligible: true, currentPlanCode: 'personal', targetPlanCode: 'free', findings: [] },
	{ eligible: 'yes', findings: 'nope' },
	{
		eligible: true,
		currentPlanCode: 'family',
		targetPlanCode: 'free_family',
		provider: 'stripe',
		effectiveAt: '2026-12-31T00:00:00Z',
		storageBytesPerMailbox: 1073741824,
		seatLimit: 6,
		overQuotaGraceDays: 30,
		findings: [
			finding('storage', 'warn', { mailboxes: [{ email: 'ada@thelemail.test', bytesUsed: 2147483648, bytesOver: 1073741824 }] }),
			finding('custom_domains', 'stops', { domains: [{ domain: 'calloway.test', addressCount: 3, addresses: ['a@calloway.test'] }] }),
			finding('members', 'unaffected'),
			finding('aliases', 'blocker'),
			finding('labels', 'unaffected'),
			finding('mystery', 'catastrophic'),
			{ severity: 'stops' },
			null
		]
	},
	{ eligible: true, blocked: false, findings: [finding('aliases', 'blocker')] },
	{ eligible: true, blocked: true, findings: [finding('storage', 'warn')] },
	{ eligible: false, ineligibleReason: 'not_owner', currentPlanCode: 'business', findings: [] },
	{ eligible: false, ineligibleReason: 'already_free', findings: [] },
	{ eligible: false, ineligibleReason: 'no_free_tier', findings: [] },
	{ eligible: false, ineligibleReason: 'no_subscription', findings: [] },
	{ eligible: false, ineligibleReason: 'something_else', findings: [] },
	{ eligible: true, provider: 'apple', findings: [] },
	{ eligible: true, provider: 'google_play', storeCancellationRequired: false, findings: [] },
	{ eligible: true, provider: 'stripe', storeCancellationRequired: true, findings: [] }
];

const previews = [];
for (const locale of locales) {
	setLocale(locale);
	for (const raw of raws) {
		const p = parseDowngradePreview(raw);
		previews.push({
			locale,
			raw,
			eligible: p.eligible,
			blocked: p.blocked,
			findings: p.findings.map((f) => ({ capability: f.capability, severity: f.severity, title: f.title, summary: f.summary, domains: f.domains?.length ?? null, mailboxes: f.mailboxes?.length ?? null })),
			sorted: sortImpact(p.findings).map((f) => f.capability),
			groups: groupsOf(p).map((g) => ({ severity: g.severity, heading: g.heading, capabilities: g.findings.map((f) => f.capability) })),
			canConfirm: canConfirm(p),
			targetPlanName: targetPlanName(p),
			storeCancelRequired: storeCancelRequired(p),
			ineligible: ineligibleMessage(p, 'Calloway')
		});
	}
}

const subs = [
	null,
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'personal', downgradeEligible: true },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'personal', downgradeEligible: false },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'free', downgradeEligible: true },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'free_family', downgradeEligible: true },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'family', downgradeEligible: true, pendingPlanCode: 'free_family', pendingPlanEffectiveAt: '2027-01-15T10:00:00Z' },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'personal', downgradeEligible: true, pendingPlanCode: 'free' },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'personal', pendingPlanCode: 'free', pendingPlanEffectiveAt: 'not a date' },
	{ status: 'active', entitled: true, cancelAtPeriodEnd: false, planCode: 'business', downgradeEligible: true, pendingPlanCode: 'free', pendingPlanEffectiveAt: '2026-03-01T23:30:00Z' }
];
const subscriptions = [];
for (const locale of locales) {
	setLocale(locale);
	for (const sub of subs) {
		subscriptions.push({ locale, sub, entryPointVisible: entryPointVisible(sub), scheduledLine: scheduledLine(sub) });
	}
}

const sizes = [0, 1, 512, 1023, 1024, 1536, 2048, 10239, 1048575, 1048576, 1572864, 5242880, 1073741823, 1073741824, 1610612736, 4294967296, 16106127360, 107374182400];
const bytes = [];
for (const locale of locales) {
	setLocale(locale);
	for (const size of sizes) bytes.push({ locale, bytes: size, text: formatBytes(size) });
}

const DAY = 86_400_000;
const base = Date.UTC(2026, 9, 1);
const dates = { end: new Date(base), suspend: new Date(base + 30 * DAY), remove: new Date(base + 90 * DAY) };
const nows = [-5 * DAY, -1, 0, 1, DAY - 1, DAY, 10 * DAY + 5, 29 * DAY + DAY / 2, 30 * DAY, 45 * DAY, 90 * DAY, 120 * DAY].map((d) => base + d);
const ladders = nows.map((now) => {
	const l = ladderFor(new Date(now), dates);
	return { now, end: base, suspend: base + 30 * DAY, remove: base + 90 * DAY, day: l.day, toSuspend: l.toSuspend, toDelete: l.toDelete };
});
const between = [[0, 0], [DAY, 0], [DAY - 1, 0], [-1, 0], [-DAY, 0], [-DAY - 1, 0], [90 * DAY + 7, 3]].map(([a, b]) => ({ from: a, to: b, days: daysBetween(new Date(a), new Date(b)) }));

writeFileSync(new URL('cases.json', dir), JSON.stringify({ previews, subscriptions, bytes, ladders, between }, null, '\t') + '\n');
console.log(`wrote ${previews.length} previews, ${subscriptions.length} subscriptions, ${bytes.length} sizes, ${ladders.length} ladders`);
