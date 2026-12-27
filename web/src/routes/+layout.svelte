<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { auth, refreshMe, logout } from '../lib/auth.svelte';
	import { api, post } from '../lib/api';

	let { children } = $props();
	let menuOpen = $state(false);
	let loginOpen = $state(false);
	let showNotes = $state(false);
	let notes = $state<any[]>([]);

	onMount(refreshMe);

	function closeMenus(e: MouseEvent) {
		if (!(e.target as HTMLElement).closest('.user-menu')) {
			menuOpen = false;
			loginOpen = false;
		}
	}
	function onKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') { menuOpen = false; loginOpen = false; showNotes = false; }
	}

	// Anonymous "Log in" menu: adult login goes straight to Janus in
	// Janus mode; everything else lands on the matching landing panel
	// (student PIN picker, standalone demo choices) instead of
	// duplicating those controls in the header.
	function gotoPanel(id: string) {
		loginOpen = false;
		const el = document.getElementById(id);
		if (el) {
			el.scrollIntoView({ behavior: 'smooth', block: 'start' });
			el.focus({ preventScroll: true });
		} else {
			// Kiosk player view: panels aren't mounted. Reload home
			// with the hash; the browser scrolls once they render.
			window.location.href = `/#${id}`;
		}
	}

	async function openNotes() {
		showNotes = !showNotes;
		if (showNotes) {
			const n = await api('/api/notifications');
			notes = n.notifications;
			await post('/api/notifications/read', {});
			auth.unread = 0;
		}
	}
</script>

<svelte:window onclick={closeMenus} onkeydown={onKeydown} />

<header>
	<a class="brand" href="/">🏕️ Marsairforce's Basecamp</a>
	<div class="spacer"></div>
	{#if auth.me && !auth.me.user}
		{#if auth.me.mode === 'janus'}
			<!-- Fleet muscle memory: identity lives top-right. Direct
			     button, no menu to hunt through; student PIN stays on
			     its landing panel. -->
			<a class="btn" href="/auth/login">Log in with Janus</a>
		{:else}
			<div class="user-menu">
				<button aria-haspopup="menu" aria-expanded={loginOpen}
					onclick={() => (loginOpen = !loginOpen)}>Log in ▾</button>
				{#if loginOpen}
					<div class="dropdown" role="menu">
						<button role="menuitem" onclick={() => gotoPanel('adult-login')}>
							👨‍👩‍👧 Parent / 🍎 Teacher demo</button>
						<button role="menuitem" onclick={() => gotoPanel('student-login')}>
							🧒 Student PIN login</button>
					</div>
				{/if}
			</div>
		{/if}
	{/if}
	{#if auth.me?.user}
		{#if auth.me.has_access}
		<button class="bell" onclick={openNotes} aria-label="Notifications">
			🔔{#if auth.unread > 0}<span class="badge">{auth.unread}</span>{/if}
		</button>
		{/if}
		<div class="user-menu">
			<button aria-haspopup="menu" aria-expanded={menuOpen}
				onclick={() => (menuOpen = !menuOpen)}>
				{#if auth.me.user.avatar && !auth.me.user.avatar.startsWith('http')}{auth.me.user.avatar} {/if}{auth.me.user.display_name} ▾
			</button>
			{#if menuOpen}
				<div class="dropdown" role="menu">
					<p class="muted small">
						{#if auth.me.user.username}@{auth.me.user.username} · {/if}{auth.me.roles.join(', ') || 'no roles granted'}
						· via {auth.me.user.auth_method}
					</p>
					{#if auth.me.roles.includes('site_admin') && auth.me.user.auth_method !== 'pin'}
						<a role="menuitem" href="#settings/database"
							onclick={() => {
								menuOpen = false;
								// Already on that hash: no hashchange fires,
								// so nudge the page's listener manually.
								if (location.hash === '#settings/database') {
									window.dispatchEvent(new HashChangeEvent('hashchange'));
								}
							}}>🛠️ Settings</a>
					{/if}
					{#if auth.me.issuer_url && auth.me.user.auth_method === 'oidc'}
						<a role="menuitem" href="{auth.me.issuer_url}/profile">Janus profile</a>
						<a role="menuitem" href="{auth.me.issuer_url}/sessions">Janus sessions</a>
					{/if}
					<button role="menuitem" onclick={logout}>Log out</button>
				</div>
			{/if}
		</div>
	{/if}
</header>

{#if showNotes}
	<div class="notes panel">
		<h3>Notifications</h3>
		{#if notes.length === 0}<p class="muted">Nothing here.</p>{/if}
		{#each notes as n}<p>{n.text}</p>{/each}
	</div>
{/if}

<main>
	{@render children()}
</main>

<footer class="muted">
	Ontario curriculum practice, K–12 · coins are capers · badges are trail markers
</footer>

<style>
	header {
		display: flex; align-items: center; gap: 0.75rem;
		padding: 0.7rem 1.1rem; border-bottom: 1px solid var(--border);
		position: sticky; top: 0; background: var(--bg); z-index: 10;
	}
	.brand { font-weight: 800; font-size: 1.15rem; color: var(--text); }
	.spacer { flex: 1; }
	/* Wide enough for admin/content tables on desktop and TV;
	   the student player keeps its own narrower reading column. */
	main {
		max-width: 1400px;
		margin: 0 auto;
		padding: clamp(0.85rem, 2vw, 1.4rem);
	}
	footer { text-align: center; padding: 1.5rem 1rem 2rem; font-size: 0.9rem; }
	.user-menu { position: relative; }
	.dropdown {
		position: absolute; right: 0; top: calc(100% + 6px); min-width: 220px;
		background: var(--panel); border: 1px solid var(--border);
		border-radius: 10px; padding: 0.7rem; display: grid; gap: 0.5rem;
	}
	.dropdown [role='menuitem'] { text-align: left; }
	.small { font-size: 0.85rem; margin: 0; }
	.bell { position: relative; }
	.badge {
		background: var(--accent); color: #451a03; border-radius: 999px;
		padding: 0 0.4rem; font-weight: 700; margin-left: 0.25rem;
	}
	.notes { max-width: 1400px; margin: 0.8rem auto 0; }
</style>
