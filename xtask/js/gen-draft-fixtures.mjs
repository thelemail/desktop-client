import { mkdirSync, writeFileSync } from 'node:fs';
import { core } from './core-loader.mjs';

const { autosaveAllowed, draftSaveStatus, mayClose } = await import(core + 'mail/draftSave.ts');

const dir = new URL('../../fixtures/compose/', import.meta.url);
mkdirSync(dir, { recursive: true });

const loads = ['loading', 'failed', 'ready'];
const bools = [false, true];
const facts = [];
for (const load of loads)
	for (const saving of bools)
		for (const failed of bools)
			for (const dirty of bools)
				for (const persisted of bools) {
					const f = { load, saving, failed, dirty, persisted };
					facts.push({ ...f, status: draftSaveStatus(f), mayClose: mayClose(f) });
				}
const autosave = loads.flatMap((load) => bools.map((sending) => ({ load, sending, allowed: autosaveAllowed(load, sending) })));

writeFileSync(new URL('draft-save.json', dir), JSON.stringify({ facts, autosave }, null, '\t') + '\n');
console.log('wrote draft save vectors');
