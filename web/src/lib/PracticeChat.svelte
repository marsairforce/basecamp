<script lang="ts">
	import { onDestroy } from 'svelte';
	import { post } from './api';

	// Practice chat: adult-initiated, walled-garden, ephemeral.
	// Split panels — other person on top, me on the bottom (each
	// viewer sees their own typing at the bottom). Keystrokes
	// stream live character-at-a-time; Enter commits the line.
	// Nothing is persisted server-side; hangup erases the room.
	let { room, onclose }: { room: any; onclose: (summary?: any) => void } = $props();

	let roomState = $state(room.state);
	let otherLines = $state<string[]>([]);
	let myLines = $state<string[]>([]);
	let otherCompose = $state('');
	let myCompose = $state('');
	let bigText = $state(true);
	let summary = $state<any>(null);
	let error = $state('');
	let ws: WebSocket | null = null;
	let soundOn = $state(
		typeof localStorage !== 'undefined' && localStorage.getItem('typewriter-sound') !== 'off');
	let audioCtx: AudioContext | null = null;
	let rootEl: HTMLElement;

	function click() {
		if (!soundOn || typeof window === 'undefined') return;
		try {
			audioCtx ??= new AudioContext();
			const t = audioCtx.currentTime;
			const buf = audioCtx.createBuffer(1, 1200, audioCtx.sampleRate);
			const d = buf.getChannelData(0);
			for (let i = 0; i < d.length; i++) d[i] = (Math.random() * 2 - 1) * (1 - i / d.length);
			const src = audioCtx.createBufferSource(); src.buffer = buf;
			const f = audioCtx.createBiquadFilter(); f.type = 'bandpass'; f.frequency.value = 2400;
			const g = audioCtx.createGain(); g.gain.value = 0.05;
			src.connect(f).connect(g).connect(audioCtx.destination); src.start(t);
		} catch {}
	}

	function connect() {
		if (ws) return;
		const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
		ws = new WebSocket(`${proto}//${location.host}/api/chat/${room.id}/ws`);
		ws.onmessage = (ev) => {
			try {
				const m = JSON.parse(ev.data);
				if (m.kind === "state") { roomState = m.state; if (roomState === 'active') connect(); }
				else if (m.kind === 'compose' && m.from !== room.me?.key) {
					otherCompose = m.text; click();
				} else if (m.kind === 'line') {
					if (m.from === room.me?.key) { myLines = [...myLines, m.text]; }
					else { otherLines = [...otherLines, m.text]; otherCompose = ''; }
				} else if (m.kind === 'ended') {
					summary = m.summary; roomState = 'ended'; ws?.close(); ws = null;
				}
			} catch {}
		};
	}
	// Connect immediately so ringing state changes arrive live.
	connect();

	async function act(action: string) {
		try {
			const r = await post(`/api/chat/${room.id}/action`, { action });
			if (action === 'answer') { roomState = r.state; connect(); }
			else { summary = r.summary; roomState = 'ended'; ws?.close(); ws = null; }
		} catch (e: any) { error = e.message; }
	}

	function onKey(e: KeyboardEvent) {
		if (roomState !== 'active') return;
		if (e.key === 'Enter') {
			e.preventDefault();
			if (myCompose.trim()) ws?.send(JSON.stringify({ kind: 'line', text: myCompose }));
			myCompose = '';
		} else if (e.key === 'Backspace') {
			e.preventDefault();
			myCompose = myCompose.slice(0, -1);
			ws?.send(JSON.stringify({ kind: 'backspace' }));
		} else if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) {
			e.preventDefault();
			if (myCompose.length < 500) {
				myCompose += e.key;
				ws?.send(JSON.stringify({ kind: 'key', text: e.key }));
				click();
			}
		}
	}

	onDestroy(() => { ws?.close(); });
</script>

<div class="chat" class:big={bigText} bind:this={rootEl}>
	<div class="bar">
		<strong>🔥 Campfire chat with {room.other?.avatar} {room.other?.name}</strong>
		<span class="muted small">Adult-started practice — not saved anywhere. Hang up and it's gone.</span>
		<span class="spacer"></span>
		<button onclick={() => (bigText = !bigText)}>{bigText ? 'Normal text' : 'Big text'}</button>
		<button onclick={() => { soundOn = !soundOn;
			try { localStorage.setItem('typewriter-sound', soundOn ? 'on' : 'off'); } catch {} }}>
			{soundOn ? '🔊 Typewriter' : '🔇 Typewriter'}</button>
		<button onclick={() => rootEl?.requestFullscreen?.()}>⛶ Fullscreen</button>
		{#if roomState !== 'ended'}<button class="danger" onclick={() => act('hangup')}>📞 Hang up</button>{/if}
	</div>
	{#if error}<p class="error" role="alert">{error}</p>{/if}

	{#if roomState === 'ringing'}
		<div class="ringing">
			{#if room.i_initiated || room.i_supervise}
				<p>📞 Ringing {room.other?.name}… waiting for them to answer.</p>
			{:else}
				<p>📞 {room.other?.avatar} {room.other?.name} wants a campfire chat with you!</p>
				<div class="row">
					<button class="primary" onclick={() => act('answer')}>✅ Answer</button>
					<button onclick={() => act('decline')}>Decline</button>
				</div>
			{/if}
		</div>
	{:else if roomState === 'ended'}
		<div class="ringing">
			<p>Campfire chat ended. Nothing was saved.</p>
			{#if summary}
				<p class="muted">{Math.round(summary.duration_secs / 60 * 10) / 10} minutes
					{#each summary.participants as p} · {p.name}: {p.wpm} wpm{/each}</p>
			{/if}
			<button class="primary" onclick={() => onclose(summary)}>Done</button>
		</div>
	{:else}
		<section class="panel other" aria-label="Their side">
			<h3>{room.other?.avatar} {room.other?.name}</h3>
			<div class="lines">
				{#each otherLines as l}<p>{l}</p>{/each}
				<p class="compose">{otherCompose}<span class="cursor">▌</span></p>
			</div>
		</section>
		<section class="panel mine" aria-label="Your side">
			<h3>{room.me?.avatar} You ({room.me?.name})</h3>
			<div class="lines">
				{#each myLines as l}<p>{l}</p>{/each}
			</div>
			<!-- svelte-ignore a11y_autofocus -->
			<input class="compose-input" autofocus placeholder="Type here — they see each letter. Enter sends the line."
				value={myCompose} onkeydown={onKey} aria-label="Type your message" />
		</section>
	{/if}
</div>

<style>
	.chat { display: flex; flex-direction: column; gap: 0.75rem; }
	.chat:fullscreen { background: #10131a; padding: 1rem; }
	.bar { display: flex; gap: 0.5rem; align-items: center; flex-wrap: wrap; }
	.spacer { flex: 1; }
	.panel { border: 1px solid #2a3040; border-radius: 12px; padding: 1rem; min-height: 28vh;
		display: flex; flex-direction: column; }
	.lines { flex: 1; overflow-y: auto; }
	.big .lines p, .big .compose-input { font-size: 1.6rem; line-height: 1.5; }
	.compose { min-height: 1.5em; }
	.cursor { animation: blink 1s steps(1) infinite; color: #f2a541; }
	@keyframes blink { 50% { opacity: 0; } }
	@media (prefers-reduced-motion: reduce) { .cursor { animation: none; } }
	.compose-input { width: 100%; padding: 0.6rem; border-radius: 8px; }
	.ringing { text-align: center; padding: 2rem; font-size: 1.3rem; }
	.row { display: flex; gap: 0.5rem; justify-content: center; }
	.danger { background: #7a2020; color: #fff; }
</style>
