import { existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const dir = process.env.THELEMAIL_WEB_CLIENT_DIR;
if (!dir || !existsSync(resolve(dir, 'packages/core/package.json'))) {
	console.error('Set THELEMAIL_WEB_CLIENT_DIR to a web-client checkout with its packages installed.');
	process.exit(1);
}

export const web = pathToFileURL(resolve(dir) + '/').href;
export const corePackage = new URL('packages/core/package.json', web).href;
export const core = new URL('packages/core/src/', web).href;

export const messagesUrl = (locale) => new URL(`packages/core/messages/${locale}.json`, web);
