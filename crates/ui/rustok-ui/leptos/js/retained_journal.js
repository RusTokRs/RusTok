// Shared Leptos browser adapter. Never resolve a mutation before IDB commit.
const DATABASE = "rustok-retained-commands";
const STORE = "commands";

function openJournal() {
    return new Promise((resolve, reject) => {
        const request = indexedDB.open(DATABASE, 1);
        let blocked = false;
        request.onupgradeneeded = () => {
            const db = request.result;
            if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE);
        };
        request.onblocked = () => {
            blocked = true;
            reject(new Error("Retained command database upgrade blocked"));
        };
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
            const db = request.result;
            if (blocked) { db.close(); return; }
            db.onversionchange = () => db.close();
            resolve(db);
        };
    });
}

async function transaction(key, expected, replacement, write) {
    const db = await openJournal();
    try {
        return await new Promise((resolve, reject) => {
            const tx = write
                ? db.transaction(STORE, "readwrite", { durability: "strict" })
                : db.transaction(STORE, "readonly");
            const store = tx.objectStore(STORE);
            let result;
            tx.oncomplete = () => resolve(result);
            tx.onabort = () => reject(tx.error ?? new Error("Retained command transaction aborted"));
            tx.onerror = () => reject(tx.error ?? new Error("Retained command transaction failed"));
            const request = store.get(key);
            request.onsuccess = () => {
                try {
                    const current = request.result === undefined ? null : request.result;
                    if (current !== null && typeof current !== "string") {
                        tx.abort();
                        return;
                    }
                    if (!write) { result = current; return; }
                    result = current === expected;
                    if (!result) return;
                    if (replacement === null) store.delete(key);
                    else store.put(replacement, key);
                } catch (error) {
                    try { tx.abort(); } finally { reject(error); }
                }
            };
        });
    } finally {
        db.close();
    }
}

export function journalRead(key) {
    return transaction(key, null, null, false);
}

export function journalCompareExchange(key, expected, replacement) {
    return transaction(key, expected, replacement, true);
}

export function journalLegacyRead(key) {
    return sessionStorage.getItem(key);
}

export function journalLegacyRemove(key, expected) {
    const current = sessionStorage.getItem(key);
    // Another hydration attempt in the same tab may have completed migration.
    if (current === null) return true;
    if (current !== expected) return false;
    sessionStorage.removeItem(key);
    return sessionStorage.getItem(key) === null;
}
