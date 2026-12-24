<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { auth, refreshMe, logout } from '../lib/auth.svelte';
	import { api, post } from '../lib/api';

	let { children } = $props();
	let menuOpen = $state(false);
	let showNotes = $state(false);
	let notes = $state<any[]>([]);

	onMount(refreshMe);

	function closeMenus(e: MouseEvent) {
		if (!(e.target as HTMLElement).closest('.user-menu')) menuOpen = false;
	}
	function onKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') { menuOpen = false; showNotes = false; }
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
	main { max-width: 1100px; margin: 0 auto; padding: 1.1rem; }
	footer { text-align: center; padding: 1.5rem 1rem 2rem; font-size: 0.9rem; }
	.user-menu { position: relative; }
	.dropdown {
		position: absolute; right: 0; top: calc(100% + 6px); min-width: 220px;
		background: var(--panel); border: 1px solid var(--border);
		border-radius: 10px; padding: 0.7rem; display: grid; gap: 0.5rem;
	}
	.small { font-size: 0.85rem; margin: 0; }
	.bell { position: relative; }
	.badge {
		background: var(--accent); color: #451a03; border-radius: 999px;
		padding: 0 0.4rem; font-weight: 700; margin-left: 0.25rem;
	}
	.notes { max-width: 1100px; margin: 0.8rem auto 0; }
</style>
