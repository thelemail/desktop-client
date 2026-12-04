import { register } from 'node:module';

const src = new URL('../../web-client/packages/core/src/', import.meta.url).href;

const hooks = `
const src = ${JSON.stringify(src)};
const mod = (code) => ({ url: 'data:text/javascript,' + encodeURIComponent(code), shortCircuit: true });
export async function resolve(specifier, context, next) {
	if (specifier === '$paraglide/messages.js') {
		return mod('export const m = globalThis.__m ?? new Proxy({}, { get: (_, k) => () => String(k) });');
	}
	if (specifier === '$core/i18n/locale.svelte' || (specifier === './locale.svelte' && context.parentURL?.includes('/i18n/'))) {
		return mod('export const i18n = { get locale() { return globalThis.__i18n.locale; }, get tag() { return globalThis.__i18n.tag; } };');
	}
	if (specifier === './locale.svelte' && context.parentURL?.includes('/mail/')) {
		return mod('export const locale = { get dateFormat() { return globalThis.__mailLocale.dateFormat; }, get timeFormat() { return globalThis.__mailLocale.timeFormat; }, get timeZone() { return globalThis.__mailLocale.timeZone; } };');
	}
	if (specifier === '$core/stores/platformDomains.svelte') {
		return mod('export function formatList(items, type) { try { return new Intl.ListFormat(globalThis.__i18n.tag, { type }).format(items); } catch { return items.join(", "); } }');
	}
	if (specifier.startsWith('$core/')) {
		const path = specifier.slice('$core/'.length);
		return next(src + path + (/\\.[a-z]+$/.test(path) ? '' : '.ts'), context);
	}
	if (specifier.startsWith('.') && !/\\.[a-z]+$/.test(specifier) && context.parentURL?.endsWith('.ts')) {
		return next(specifier + '.ts', context);
	}
	return next(specifier, context);
}`;

register('data:text/javascript,' + encodeURIComponent(hooks));

const TAGS = { en: 'en', de: 'de', fr: 'fr', pt: 'pt-PT' };

globalThis.__i18n = { locale: 'en', tag: 'en' };
globalThis.__mailLocale = { dateFormat: 'dmy', timeFormat: '24', timeZone: 'UTC' };

export function setLocale(locale) {
	globalThis.__i18n = { locale, tag: TAGS[locale] };
}

export function setMailLocale(dateFormat, timeFormat, timeZone) {
	globalThis.__mailLocale = { dateFormat, timeFormat, timeZone };
	process.env.TZ = timeZone;
}

export const core = src;
