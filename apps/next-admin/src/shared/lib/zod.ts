import { z } from 'zod';

// Configure before any admin-owned schema is constructed. Zod's default
// object-schema optimization probes Function(), which triggers enforced CSP
// even if the library catches the exception and falls back to interpretation.
z.config({ jitless: true });

export { z };
