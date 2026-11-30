(() => {
	const errors = [];

	const request = (req) =>
		new Promise((resolve, reject) => {
			req.onsuccess = () => resolve(req.result);
			req.onerror = () => reject(req.error);
		});

	const open = (name) =>
		new Promise((resolve, reject) => {
			const req = indexedDB.open(name);
			req.onupgradeneeded = () => req.transaction.abort();
			req.onsuccess = () => resolve(req.result);
			req.onerror = () => (req.error && req.error.name === 'AbortError' ? resolve(null) : reject(req.error));
			req.onblocked = () => reject(new DOMException('blocked', 'BlockedError'));
		});

	const failed = (what, err) => {
		errors.push(`${what}: ${(err && err.name) || 'Error'}`);
		return null;
	};

	const all = async (db, store) => {
		if (!db) return [];
		if (!db.objectStoreNames.contains(store)) return [];
		return request(db.transaction(store, 'readonly').objectStore(store).getAll());
	};

	const count = async (db, store) => {
		if (!db || !db.objectStoreNames.contains(store)) return 0;
		return request(db.transaction(store, 'readonly').objectStore(store).count());
	};

	const prefs = () => {
		const keys = {
			theme: 'thelemail.theme',
			locale: 'thelemail.locale',
			listWidth: 'thelemail.mail.listWidth',
			composeExpanded: 'thelemail.compose.expanded',
			replyPane: 'thelemail.reply.pane'
		};
		const out = {};
		for (const [field, key] of Object.entries(keys)) {
			const value = localStorage.getItem(key);
			if (value !== null) out[field] = value;
		}
		return out;
	};

	const read = async () => {
		const dump = { seen: null, tlog: null, prefs: null, vaultCount: null, accountsCount: null, errors };

		const main = await open('thelemail').catch((err) => failed('thelemail', err));
		if (main) {
			dump.seen = await all(main, 'directory_seen').catch((err) => failed('directory_seen', err));
			dump.vaultCount = await count(main, 'vault').catch((err) => failed('vault', err));
			dump.accountsCount = await count(main, 'accounts').catch((err) => failed('accounts', err));
			main.close();
		} else if (!errors.length) {
			dump.seen = [];
		}

		const log = await open('thelemail-tlog').catch((err) => failed('thelemail-tlog', err));
		if (log) {
			dump.tlog = await all(log, 'log-state').catch((err) => failed('log-state', err));
			log.close();
		} else if (!errors.some((e) => e.startsWith('thelemail-tlog'))) {
			dump.tlog = [];
		}

		try {
			dump.prefs = prefs();
		} catch (err) {
			failed('localStorage', err);
		}
		return dump;
	};

	read()
		.catch((err) => ({ errors: [...errors, `read: ${(err && err.name) || 'Error'}`] }))
		.then((dump) => window.ipc.postMessage(JSON.stringify(dump)));
})();
