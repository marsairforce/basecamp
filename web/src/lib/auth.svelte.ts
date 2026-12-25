import { api, post } from './api';

export interface Me {
	app_name: string;
	mode: 'standalone' | 'janus';
	issuer_url: string | null;
	has_access: boolean;
	roles: string[];
	user: {
		sub: string;
		display_name: string;
		roles: string[];
		profile_id: number | null;
		auth_method: string;
		username: string | null;
		avatar: string | null;
	} | null;
}

export const auth = $state<{ me: Me | null; unread: number }>({ me: null, unread: 0 });

export async function refreshMe() {
	try {
		auth.me = await api<Me>('/api/me');
	} catch {
		auth.me = null;
	}
	// No-access users get no bell and no notifications call.
	if (auth.me?.user && auth.me.has_access) {
		try {
			const n = await api('/api/notifications');
			auth.unread = n.unread;
		} catch { auth.unread = 0; }
	} else {
		auth.unread = 0;
	}
}

export async function logout() {
	const r = await post('/auth/logout', {});
	await refreshMe();
	if (r.redirect && r.redirect !== '/') window.location.href = r.redirect;
	else window.location.href = '/';
}

export const hasRole = (role: string) => !!auth.me?.roles.includes(role);
