<script lang="ts">
	import { api, post } from './api';

	// Pheme forum: persisted class discussion boards (vBulletin
	// spirit, not PHP). Markdown-lite: **bold**, *italic*, `code`,
	// - lists, [text](https://…) links. HTML is escaped first.
	let { onclose }: { onclose: () => void } = $props();
	let boards = $state<any[]>([]);
	let board = $state<any>(null);
	let threads = $state<any[]>([]);
	let thread = $state<any>(null);
	let flags = $state<any[]>([]);
	let newTitle = $state(''); let newBody = $state(''); let reply = $state('');
	let error = $state('');

	function md(src: string): string {
		const esc = src.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
		return esc.split(/\n{2,}/).map((para) => {
			const lines = para.split('\n');
			if (lines.every((l) => l.trim().startsWith('- '))) {
				return '<ul>' + lines.map((l) => `<li>${inline(l.trim().slice(2))}</li>`).join('') + '</ul>';
			}
			return `<p>${lines.map(inline).join('<br>')}</p>`;
		}).join('');
	}
	function inline(s: string): string {
		return s
			.replace(/`([^`]+)`/g, '<code>$1</code>')
			.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
			.replace(/\*([^*]+)\*/g, '<em>$1</em>')
			.replace(/\[([^\]]+)\]\((https?:[^)\s]+)\)/g,
				'<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
	}

	async function loadBoards() {
		try { boards = (await api('/api/forum/boards')).boards ?? []; }
		catch (e: any) { error = e.message; }
	}
	loadBoards();

	async function openBoard(b: any) {
		board = b; thread = null;
		try {
			threads = (await api(`/api/forum/boards/${b.id}/threads`)).threads ?? [];
			flags = b.moderator ? (await api(`/api/forum/boards/${b.id}/flags`)).flags ?? [] : [];
		} catch (e: any) { error = e.message; }
	}
	async function openThread(t: any) {
		try { thread = await api(`/api/forum/threads/${t.id}`); }
		catch (e: any) { error = e.message; }
	}
	async function createThread() {
		try {
			const r = await post(`/api/forum/boards/${board.id}/threads`,
				{ title: newTitle, body: newBody });
			newTitle = ''; newBody = '';
			await openThread({ id: r.id });
		} catch (e: any) { error = e.message; }
	}
	async function sendReply() {
		try {
			await post(`/api/forum/threads/${thread.id}/posts`, { body: reply });
			reply = ''; await openThread(thread);
		} catch (e: any) { error = e.message; }
	}
	async function moderate(action: string) {
		try {
			await post(`/api/forum/threads/${thread.id}/moderate`, { action });
			if (action === 'delete') { thread = null; await openBoard(board); }
			else await openThread(thread);
		} catch (e: any) { error = e.message; }
	}
	async function postAction(p: any, action: string) {
		try {
			await post(`/api/forum/posts/${p.id}/${action}`, action === 'flag' ? { reason: '' } : {});
			if (action === 'delete') await openThread(thread);
			else error = 'Flagged for the teacher.';
		} catch (e: any) { error = e.message; }
	}
	async function resolveFlag(f: any) {
		try { await post(`/api/forum/flags/${f.id}/resolve`, {}); await openBoard(board); }
		catch (e: any) { error = e.message; }
	}
</script>

<div class="row" style="justify-content:space-between;align-items:center">
	<h1>🔥 Campfire boards</h1>
	<button onclick={onclose}>Back</button>
</div>
<p class="muted">Gather round your class campfire board. Posts stay here for the class —
	be kind, stay on topic. Markdown-lite: **bold**, *italic*, `code`, - lists.</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}

{#if thread}
	<p><button onclick={() => { thread = null; openBoard(board); }}>← {board.title}</button></p>
	<h2>{thread.title} {#if thread.locked}<span class="chip">🔒 locked</span>{/if}</h2>
	{#if thread.moderator}
		<div class="row">
			<button onclick={() => moderate('pin')}>📌 Pin</button>
			<button onclick={() => moderate('unpin')}>Unpin</button>
			<button onclick={() => moderate(thread.locked ? 'unlock' : 'lock')}>
				{thread.locked ? '🔓 Unlock' : '🔒 Lock'}</button>
			<button onclick={() => moderate('delete')}>🗑️ Delete thread</button>
		</div>
	{/if}
	{#each thread.posts as p}
		<div class="panel">
			<p class="muted small"><strong>{p.author_name}</strong> ·
				{new Date(p.created_at * 1000).toLocaleString()}</p>
			<div>{@html md(p.body)}</div>
			<div class="row">
				{#if p.mine || thread.moderator}
					<button onclick={() => postAction(p, 'delete')}>Delete</button>{/if}
				<button onclick={() => postAction(p, 'flag')}>🚩 Flag</button>
			</div>
		</div>
	{/each}
	{#if !thread.locked || thread.moderator}
		<div class="panel">
			<h3>Reply</h3>
			<textarea rows="4" bind:value={reply} placeholder="Write your reply…"></textarea>
			<p><button class="primary" disabled={!reply.trim()} onclick={sendReply}>Post reply</button></p>
		</div>
	{:else}<p class="muted">🔒 This thread is locked by the teacher.</p>{/if}

{:else if board}
	<p><button onclick={() => { board = null; loadBoards(); }}>← All boards</button></p>
	<h2>{board.title}</h2>
	{#if board.description}<p class="muted">{board.description}</p>{/if}
	{#if flags.length}
		<div class="panel"><h3>🚩 Flagged posts</h3>
			{#each flags as f}
				<p><strong>{f.author_name}</strong>: {f.body}
					<button onclick={() => resolveFlag(f)}>Resolve</button></p>
			{/each}
		</div>
	{/if}
	<table>
		<thead><tr><th>Thread</th><th>Started by</th><th>Posts</th><th>Last post</th></tr></thead>
		<tbody>
			{#each threads as t}
				<tr class="clickable" onclick={() => openThread(t)}>
					<td>{#if t.pinned}📌 {/if}{#if t.locked}🔒 {/if}{t.title}</td>
					<td>{t.author_name}</td><td>{t.posts}</td>
					<td>{new Date(t.last_post_at * 1000).toLocaleDateString()}</td>
				</tr>
			{/each}
		</tbody>
	</table>
	{#if !threads.length}<p class="muted">No threads yet — start the first one.</p>{/if}
	<div class="panel">
		<h3>New thread</h3>
		<label>Title <input bind:value={newTitle} /></label>
		<textarea rows="4" bind:value={newBody} placeholder="First post…"></textarea>
		<p><button class="primary" disabled={!newTitle.trim() || !newBody.trim()}
			onclick={createThread}>Start thread</button></p>
	</div>

{:else}
	{#if !boards.length}
		<p class="muted">No class board yet. Your teacher creates the board for your classroom.</p>
	{/if}
	<div class="grid">
		{#each boards as b}
			<div class="panel">
				<h2>{b.title}</h2>
				<p class="muted">{b.classroom_name}{#if b.description} · {b.description}{/if}</p>
				<button class="primary" onclick={() => openBoard(b)}>Open board</button>
			</div>
		{/each}
	</div>
{/if}

<style>
	textarea { width: 100%; }
</style>
