import './core-loader.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { core } from './web-client.mjs';

const { readinessOf } = await import(core + 'mail/accountReadiness.ts');

const dir = new URL('../../fixtures/readiness/', import.meta.url);
mkdirSync(dir, { recursive: true });

const flags = [false, true];
const probes = ['idle', 'pending', 'ok', 'failed'];
const cases = [];
for (const unlocked of flags) {
	for (const restorable of flags) {
		for (const sessionLost of flags) {
			for (const probe of probes) {
				for (const countsLoaded of flags) {
					const facts = { unlocked, restorable, sessionLost, probe, countsLoaded };
					cases.push({ facts, readiness: readinessOf(facts) });
				}
			}
		}
	}
}

writeFileSync(new URL('cases.json', dir), JSON.stringify(cases, null, '\t') + '\n');
