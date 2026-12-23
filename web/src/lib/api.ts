// Thin fetch wrapper: JSON in/out, CSRF double-submit header from
// the basecamp_csrf cookie (fleet pattern), error text surfaced.

function csrf(): string {
	const m = document.cookie.match(/(?:^|;\s*)basecamp_csrf=([^;]+)/);
	return m ? decodeURIComponent(m[1]) : '';
}

export async function api<T = any>(path: string, init: RequestInit = {}): Promise<T> {
	const headers: Record<string, string> = {
		'content-type': 'application/json',
		...(init.headers as Record<string, string> | undefined)
	};
	if (init.method && init.method !== 'GET') headers['x-csrf-token'] = csrf();
	const resp = await fetch(path, { ...init, headers });
	const text = await resp.text();
	let body: any = {};
	try { body = text ? JSON.parse(text) : {}; } catch { body = { error: text }; }
	if (!resp.ok) throw new Error(body.error || `request failed (${resp.status})`);
	return body as T;
}

export const post = <T = any>(path: string, data: unknown) =>
	api<T>(path, { method: 'POST', body: JSON.stringify(data) });
export const put = <T = any>(path: string, data: unknown) =>
	api<T>(path, { method: 'PUT', body: JSON.stringify(data) });
