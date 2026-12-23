<script lang="ts">
	import { onMount } from 'svelte';
	import { api, post, put } from '../lib/api';
	import { auth, refreshMe, hasRole } from '../lib/auth.svelte';

	let view = $state('home');
	let error = $state('');
	let notice = $state('');

	// landing / picker
	let picker = $state<any[]>([]);
	let pinProfile = $state<any>(null);
	let pin = $state('');

	// kiosk setup
	let kioskSubject = $state('mathematics');
	let kioskLevel = $state(2);
	let kioskCount = $state(10);
	let kioskSkills = $state<any[]>([]);

	// player
	let playing = $state<any>(null); // {skill, items, kiosk}
	let idx = $state(0);
	let results = $state<any[]>([]);
	let feedback = $state<any>(null);
	let tries = $state(0);
	let itemStart = $state(0);
	let entry = $state('');
	let lineValue = $state(50);
	let matchSel = $state<string | null>(null);
	let matchPairs = $state<Record<string, string>>({});
	let wordHidden = $state(false);
	let exactCase = $state(false);
	let setResult = $state<any>(null);

	// student
	let home = $state<any>(null);
	let store = $state<any>(null);

	// parent / teacher
	let parentData = $state<any>(null);
	let teacherData = $state<any>(null);
	let selectedChild = $state<number>(0);
	let goalsForm = $state({ minutes_math: 15, minutes_language: 15, days_per_week: 5 });
	let rewards = $state<any[]>([]);
	let rewardForm = $state<any>({ id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 });
	let newStudent = $state({ display_name: '', avatar: '🦊', pin: '', janus_sub: '' });
	let recommendSkill = $state('');
	let resetPin = $state('');

	// content / admin
	let contentSkills = $state<any[]>([]);
	let contentWords = $state<any[]>([]);
	let editSkill = $state<any>(null);
	let newWord = $state({ word: '', level: 1, kind: 'sight', hint: '' });
	let adminData = $state<any>(null);

	const item = $derived(playing?.items?.[idx]);

	onMount(async () => {
		await refreshMe();
		route();
		try {
			const p = await api('/api/profiles/picker');
			picker = p.profiles;
			const k = await api('/api/kiosk/skills');
			kioskSkills = k.skills;
		} catch (e: any) { error = e.message; }
	});

	function route() {
		if (!auth.me?.user) { view = 'home'; return; }
		if (!auth.me.has_access) { view = 'noaccess'; return; }
		if (hasRole('student') && auth.me.user.auth_method === 'pin') loadStudent();
		else if (hasRole('parent')) loadParent();
		else if (hasRole('teacher')) loadTeacher();
		else if (hasRole('content_admin')) loadContent();
		else if (hasRole('site_admin')) loadAdmin();
		else if (hasRole('student')) loadStudent();
		else view = 'home';
	}

	async function guard(fn: () => Promise<void>) {
		error = ''; notice = '';
		try { await fn(); } catch (e: any) { error = e.message; }
	}

	// ----- logins -----
	async function pinLogin() {
		await guard(async () => {
			await post('/api/login/pin', { profile_id: pinProfile.id, pin });
			pin = '';
			await refreshMe();
			route();
		});
	}
	async function demoLogin(role: string) {
		await guard(async () => {
			await post('/api/login/demo', { role });
			await refreshMe();
			route();
		});
	}

	// ----- player -----
	async function startSet(skillSlug: string | null, kiosk: boolean) {
		await guard(async () => {
			const body: any = kiosk && !skillSlug
				? { subject: kioskSubject, level: kioskLevel, count: kioskCount }
				: { skill: skillSlug, count: 10 };
			const data = await post(kiosk ? '/api/kiosk/start' : '/api/set/start', body);
			playing = { ...data, kiosk };
			idx = 0; results = []; feedback = null; tries = 0;
			setResult = null; entry = ''; matchPairs = {}; matchSel = null;
			wordHidden = false;
			itemStart = Date.now();
			if (data.items[0]?.kind === 'number-line') {
				lineValue = Math.round((data.items[0].line_min + data.items[0].line_max) / 2);
			}
			view = 'player';
		});
	}

	async function submit(response: string) {
		if (!item || feedback?.correct) return;
		await guard(async () => {
			// Sight-word exact-case option is a client-side stricter check
			// on top of the server grade.
			let graded = await post('/api/answer', { token: item.token, response });
			if (item.kind === 'entry-word' && exactCase && graded.correct) {
				const want = item.prompt.replace('Type the word: ', '');
				if (response.trim() !== want) {
					graded = { ...graded, correct: false,
						explanation: `Check the capital letters: it is “${want}”.` };
				}
			}
			const firstTry = tries === 0;
			if (graded.correct || tries >= 1) {
				results = [...results, {
					first_try_correct: firstTry && graded.correct,
					final_correct: graded.correct,
					hints: 0,
					ms: Date.now() - itemStart,
					misconception: graded.misconception || ''
				}];
				feedback = { ...graded, done: true };
			} else {
				// Wrong answers teach: worked step, one retry, move on.
				tries += 1;
				feedback = { ...graded, done: false };
			}
		});
	}

	async function nextItem() {
		feedback = null; tries = 0; entry = ''; matchPairs = {}; matchSel = null;
		wordHidden = false;
		if (idx + 1 < playing.items.length) {
			idx += 1;
			itemStart = Date.now();
			if (item?.kind === 'number-line') {
				lineValue = Math.round((item.line_min + item.line_max) / 2);
			}
		} else {
			await finishSet();
		}
	}

	async function finishSet() {
		const correct = results.filter((r) => r.first_try_correct).length;
		if (playing.kiosk) {
			setResult = {
				kiosk: true,
				score: Math.round((correct / Math.max(1, results.length)) * 100),
				correct, total: results.length
			};
			view = 'result';
			return;
		}
		await guard(async () => {
			setResult = await post('/api/set/complete', {
				skill: playing.skill.slug, results
			});
			setResult.correct = correct;
			setResult.total = results.length;
			view = 'result';
			await refreshMe();
		});
	}

	function cancelSet() {
		// Cancel any time, like the original Math Capers menu button.
		playing = null;
		if (auth.me?.user && hasRole('student')) loadStudent();
		else view = 'home';
	}

	function matchTap(side: 'left' | 'right', value: string) {
		if (side === 'left') { matchSel = value; return; }
		if (matchSel) {
			matchPairs = { ...matchPairs, [matchSel]: value };
			matchSel = null;
		}
	}

	// ----- student -----
	async function loadStudent() {
		await guard(async () => {
			home = await api('/api/student/home');
			view = 'student';
		});
	}
	async function loadStore() {
		await guard(async () => {
			store = await api('/api/student/store');
			view = 'store';
		});
	}
	async function redeem(id: number) {
		await guard(async () => {
			await post('/api/student/redeem', { reward_id: id });
			notice = 'Redeemed! A parent has been notified — time to pay up.';
			await loadStore();
		});
	}

	// ----- parent -----
	async function loadParent() {
		await guard(async () => {
			parentData = await api('/api/parent/children');
			if (parentData.children.length && !selectedChild) {
				selectedChild = parentData.children[0].id;
			}
			await loadRewards();
			view = 'parent';
		});
	}
	async function loadRewards() {
		if (!selectedChild) { rewards = []; return; }
		const r = await api(`/api/parent/rewards?student_id=${selectedChild}`);
		rewards = r.rewards;
	}
	async function saveGoals() {
		await guard(async () => {
			await post('/api/parent/goals', { student_id: selectedChild, ...goalsForm });
			notice = 'Goals saved.';
		});
	}
	async function saveReward() {
		await guard(async () => {
			const body = { student_id: selectedChild, name: rewardForm.name,
				price: Number(rewardForm.price), stock: Number(rewardForm.stock),
				cooldown_days: Number(rewardForm.cooldown_days) };
			if (rewardForm.id) await put(`/api/parent/rewards/${rewardForm.id}`, body);
			else await post('/api/parent/rewards', body);
			rewardForm = { id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 };
			await loadRewards();
			notice = 'Reward saved.';
		});
	}
	async function deleteReward(id: number) {
		await guard(async () => {
			await api(`/api/parent/rewards/${id}`, { method: 'DELETE' });
			await loadRewards();
		});
	}
	async function decide(id: number, action: string) {
		await guard(async () => {
			await post(`/api/parent/redemptions/${id}/decide`, { action });
			await loadParent();
		});
	}
	async function addStudent(role: 'parent' | 'teacher') {
		await guard(async () => {
			await post(`/api/${role}/students`, newStudent);
			newStudent = { display_name: '', avatar: '🦊', pin: '', janus_sub: '' };
			notice = 'Student created. They can log in with their PIN on this device.';
			if (role === 'parent') await loadParent(); else await loadTeacher();
		});
	}
	async function doResetPin() {
		await guard(async () => {
			await post('/api/parent/reset-pin', { student_id: selectedChild, pin: resetPin });
			resetPin = '';
			notice = 'PIN reset; old PIN sessions were signed out.';
		});
	}
	async function recommend(role: 'parent' | 'teacher') {
		await guard(async () => {
			await post(role === 'parent' ? '/api/parent/recommend' : '/api/teacher/assign', {
				student_id: selectedChild, skill: recommendSkill, note: ''
			});
			notice = 'Added to their Recommended shelf.';
		});
	}

	// ----- teacher / content / admin -----
	async function loadTeacher() {
		await guard(async () => {
			teacherData = await api('/api/teacher/roster');
			if (teacherData.students.length && !selectedChild) {
				selectedChild = teacherData.students[0].id;
			}
			view = 'teacher';
		});
	}
	async function loadContent() {
		await guard(async () => {
			const s = await api('/api/skills');
			contentSkills = s.skills;
			const w = await api('/api/content/words');
			contentWords = w.words;
			view = 'content';
		});
	}
	async function saveSkill() {
		await guard(async () => {
			await put(`/api/content/skills/${editSkill.slug}`, {
				name: editSkill.name, template: editSkill.template,
				params_json: JSON.stringify(editSkill.params)
			});
			editSkill = null;
			await loadContent();
			notice = 'Skill saved to the user layer.';
		});
	}
	async function loadAdmin() {
		await guard(async () => {
			adminData = await api('/api/admin/profiles');
			view = 'admin';
		});
	}

	const child = $derived(
		parentData?.children?.find((c: any) => c.id === selectedChild) ||
		teacherData?.students?.find((c: any) => c.id === selectedChild)
	);
</script>

{#if error}<p class="error panel">{error}</p>{/if}
{#if notice}<p class="good panel">{notice}</p>{/if}

{#if view === 'noaccess'}
	<div class="panel">
		<h1>Not granted yet</h1>
		<p>You are signed in, but you have not been granted access to
			Marsairforce's Basecamp yet. An administrator must grant your
			account a role (student, parent, teacher, content_admin or
			site_admin) in Janus.</p>
		{#if auth.me?.issuer_url}<a class="btn" href={auth.me.issuer_url}>Open Janus</a>{/if}
	</div>

{:else if view === 'home'}
	<h1>🏕️ Basecamp</h1>
	<p class="muted">Return to base, cement the foundations, climb again.
		Practice for the Ontario curriculum, kindergarten to grade 12.</p>
	<div class="grid">
		<div class="panel">
			<h2>🎮 Kiosk — just play</h2>
			<p class="muted">The Math Capers way: pick a topic, a level and
				how many questions. No login, nothing saved.</p>
			<div class="row">
				<select bind:value={kioskSubject} aria-label="Subject">
					<option value="mathematics">Mathematics</option>
					<option value="language">Language</option>
				</select>
				<select bind:value={kioskLevel} aria-label="Level">
					{#each [1, 2, 3, 4] as l}<option value={l}>Level {l}</option>{/each}
				</select>
				<select bind:value={kioskCount} aria-label="Questions">
					{#each [5, 10, 15, 20] as n}<option value={n}>{n} questions</option>{/each}
				</select>
			</div>
			<p><button class="primary big" onclick={() => startSet(null, true)}>▶ Start</button></p>
			<details>
				<summary>Or pick a set</summary>
				<div class="row" style="margin-top:.5rem">
					{#each kioskSkills as s}
						<button onclick={() => startSet(s.slug, true)}>{s.name}</button>
					{/each}
				</div>
			</details>
		</div>

		<div class="panel">
			<h2>🧒 Student login</h2>
			{#if picker.length === 0}
				<p class="muted">No remembered student profile on this device yet.
					A parent or teacher logs in first and creates one.</p>
			{:else}
				<div class="row">
					{#each picker as p}
						<button class="big" class:active={pinProfile?.id === p.id}
							onclick={() => (pinProfile = p)}>
							{p.avatar} {p.display_name}
						</button>
					{/each}
				</div>
				{#if pinProfile}
					<p class="row">
						<input type="password" inputmode="numeric" autocomplete="off"
							placeholder="PIN" bind:value={pin}
							onkeydown={(e) => e.key === 'Enter' && pinLogin()} />
						<button class="primary big" onclick={pinLogin}>Log in</button>
					</p>
					{#if auth.me?.mode === 'standalone'}
						<p class="muted">Demo student PIN: 1234</p>
					{/if}
				{/if}
			{/if}
		</div>

		<div class="panel">
			<h2>👨‍👩‍👧 Parent / 🍎 Teacher</h2>
			{#if auth.me?.mode === 'janus'}
				<p class="muted">Sign in through Janus. Your role there decides
					what you see here.</p>
				<a class="btn primary big" href="/auth/login">Log in with Janus</a>
			{:else}
				<p class="muted">Standalone demo mode — no Janus configured.
					These seeded demo accounts show each login:</p>
				<div class="row">
					<button class="big" onclick={() => demoLogin('parent')}>👨‍👩‍👧 Demo parent</button>
					<button class="big" onclick={() => demoLogin('teacher')}>🍎 Demo teacher</button>
					<button onclick={() => demoLogin('content_admin')}>Content admin</button>
					<button onclick={() => demoLogin('site_admin')}>Site admin</button>
				</div>
			{/if}
		</div>
	</div>

{:else if view === 'player' && playing && item}
	<div class="panel player">
		<div class="row" style="justify-content:space-between">
			<strong>{playing.skill.name}</strong>
			<span class="muted">{idx + 1} of {playing.items.length}</span>
			<button onclick={cancelSet}>✕ Cancel</button>
		</div>
		<div class="progress"><div style="width:{(idx / playing.items.length) * 100}%"></div></div>

		<p class="prompt">{item.prompt}</p>

		{#if item.kind === 'choice'}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done}
						onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
		{:else if item.kind === 'entry-number'}
			<div class="row">
				<input class="entry" inputmode="numeric" bind:value={entry}
					disabled={!!feedback?.done}
					onkeydown={(e) => e.key === 'Enter' && submit(entry)} />
				<button class="primary big" disabled={!!feedback?.done}
					onclick={() => submit(entry)}>Check</button>
			</div>
		{:else if item.kind === 'entry-word'}
			<div class="row">
				<button onclick={() => (wordHidden = !wordHidden)}>
					{wordHidden ? '👀 Show the word' : '🙈 Hide it and type from memory'}
				</button>
				<label><input type="checkbox" bind:checked={exactCase} /> exact capital letters</label>
			</div>
			{#if wordHidden}<p class="muted">(word hidden)</p>{/if}
			<div class="row">
				<input class="entry" autocomplete="off" autocapitalize="off"
					bind:value={entry} disabled={!!feedback?.done}
					onkeydown={(e) => e.key === 'Enter' && submit(entry)} />
				<button class="primary big" disabled={!!feedback?.done}
					onclick={() => submit(entry)}>Check</button>
			</div>
		{:else if item.kind === 'number-line'}
			<p class="line-value">{lineValue}</p>
			<input class="line" type="range" min={item.line_min} max={item.line_max}
				step={item.line_step} bind:value={lineValue} disabled={!!feedback?.done} />
			<div class="row" style="justify-content:space-between">
				<span>{item.line_min}</span><span>{item.line_max}</span>
			</div>
			<button class="primary big" disabled={!!feedback?.done}
				onclick={() => submit(String(lineValue))}>Place it there</button>
		{:else if item.kind === 'match'}
			<p class="muted">Tap a word on the left, then its match on the right.</p>
			<div class="match">
				<div>
					{#each item.left as l}
						<button class="big" class:active={matchSel === l}
							class:paired={!!matchPairs[l]}
							onclick={() => matchTap('left', l)}>
							{l}{#if matchPairs[l]} → {matchPairs[l]}{/if}
						</button>
					{/each}
				</div>
				<div>
					{#each item.right as r}
						<button class="big" onclick={() => matchTap('right', r)}>{r}</button>
					{/each}
				</div>
			</div>
			<button class="primary big" disabled={!!feedback?.done}
				onclick={() => submit(JSON.stringify(matchPairs))}>Check matches</button>
		{/if}

		{#if feedback}
			<div class="feedback" class:good={feedback.correct}>
				<p>{feedback.correct ? '✅ That’s it!' : '💡 Not quite — here’s the idea:'}</p>
				<p>{feedback.explanation}</p>
				{#if feedback.done}
					<button class="primary big" onclick={nextItem}>
						{idx + 1 < playing.items.length ? 'Next ▶' : 'Finish 🏁'}
					</button>
				{:else}
					<p class="muted">Have another try.</p>
				{/if}
			</div>
		{/if}
	</div>

{:else if view === 'result' && setResult}
	<div class="panel" style="text-align:center">
		{#if setResult.kiosk}
			<h1>🏁 {setResult.score}%</h1>
			<p>{setResult.correct} of {setResult.total} right on the first try.
				Nothing was saved — that’s the kiosk way.</p>
			<button class="primary big" onclick={() => (view = 'home')}>Back to the menu</button>
		{:else}
			<h1>{setResult.new_badge ? '🏅 New trail marker!' : '🏁 Set complete'}</h1>
			<p>{setResult.correct} of {setResult.total} right on the first try.</p>
			{#if setResult.coins_earned > 0}
				<p class="coins">+{setResult.coins_earned} capers 🪙
					(balance {setResult.balance})</p>
			{/if}
			{#if setResult.plan_just_done}
				<p>🎉 Today’s expedition is complete! Streak: {setResult.streak} day(s).</p>
			{/if}
			{#if setResult.backfill}
				<p>That one was tricky. Let’s strengthen the ground under it first:</p>
				<button class="primary big" onclick={() => startSet(setResult.backfill.slug, false)}>
					▶ {setResult.backfill.name}
				</button>
			{/if}
			<p><button class="big" onclick={loadStudent}>Back to basecamp</button></p>
		{/if}
	</div>

{:else if view === 'student' && home}
	<div class="row" style="justify-content:space-between">
		<h1>🏕️ Today’s expedition</h1>
		<div class="row">
			<span class="chip">🪙 {home.balance} capers</span>
			<span class="chip">🔥 {home.streak}-day streak</span>
			<button class="primary" onclick={loadStore}>🛒 Reward store</button>
		</div>
	</div>
	<p class="muted">
		Goal: {home.goals.minutes_math} min math + {home.goals.minutes_language} min language
		· done so far: {Math.round(home.goals.credit_math)} + {Math.round(home.goals.credit_language)}
		{#if home.goals.plan_done_today}· ✅ plan complete today{/if}
	</p>
	<h2>Today’s plan</h2>
	<div class="grid">
		{#each home.plan as p}
			<div class="panel">
				<h3>{p.skill.name}</h3>
				<p class="muted">{p.why}</p>
				<button class="primary big" onclick={() => startSet(p.skill.slug, false)}>▶ Start</button>
			</div>
		{/each}
	</div>
	{#if home.recommended.length}
		<h2>Recommended for you</h2>
		<div class="grid">
			{#each home.recommended as r}
				<div class="panel">
					<h3>{r.skill.name}</h3>
					{#if r.note}<p class="muted">{r.note}</p>{/if}
					<button class="primary big" onclick={() => startSet(r.skill.slug, false)}>▶ Start</button>
				</div>
			{/each}
		</div>
	{/if}
	{#if home.badges.length}
		<h2>Trail markers 🏅</h2>
		<div class="row">
			{#each home.badges as b}<span class="chip solid">🏅 {b.name}</span>{/each}
		</div>
	{/if}
	<h2>Pick anything</h2>
	<div class="row">
		{#each home.pick_anything as s}
			<button onclick={() => startSet(s.slug, false)}>
				{s.name} <span class="chip {s.state}">{s.state}</span>
			</button>
		{/each}
	</div>

{:else if view === 'store' && store}
	<div class="row" style="justify-content:space-between">
		<h1>🛒 Reward store</h1>
		<span class="chip">🪙 {store.balance} capers</span>
	</div>
	<div class="grid">
		{#each store.rewards as r}
			<div class="panel">
				<h3>{r.name}</h3>
				<p>🪙 {r.price} capers
					{#if r.stock >= 0}· {r.stock} left{/if}
					{#if r.cooldown_days}· once every {r.cooldown_days} days{/if}</p>
				<button class="primary big" disabled={store.balance < r.price}
					onclick={() => redeem(r.id)}>
					{store.balance < r.price ? 'Keep earning' : 'Redeem'}
				</button>
			</div>
		{/each}
	</div>
	{#if store.redemptions.length}
		<h2>Your redemptions</h2>
		<table><tbody>
			{#each store.redemptions as r}
				<tr><td>{r.name}</td><td>{r.price} 🪙</td><td>{r.status}</td></tr>
			{/each}
		</tbody></table>
	{/if}
	<h2>Capers ledger</h2>
	<table><tbody>
		{#each store.ledger as l}
			<tr><td>{l.delta > 0 ? '+' : ''}{l.delta}</td><td>{l.reason}</td></tr>
		{/each}
	</tbody></table>
	<p><button onclick={loadStudent}>← Back to basecamp</button></p>

{:else if view === 'parent' && parentData}
	<h1>👨‍👩‍👧 Parent</h1>
	{#if parentData.pending_redemptions.length}
		<div class="panel">
			<h2>⏰ Time to pay up</h2>
			{#each parentData.pending_redemptions as r}
				<div class="row">
					<span>{r.name} — {r.price} capers</span>
					<button class="primary" onclick={() => decide(r.id, 'fulfil')}>Fulfilled ✓</button>
					<button onclick={() => decide(r.id, 'refund')}>Refund</button>
				</div>
			{/each}
		</div>
	{/if}
	<div class="row">
		<label>Child
			<select bind:value={selectedChild} onchange={loadRewards}>
				{#each parentData.children as c}<option value={c.id}>{c.avatar} {c.display_name}</option>{/each}
			</select>
		</label>
	</div>
	{#if child}
		<p class="muted">🪙 {child.analytics.balance} capers · 🔥 {child.analytics.streak}-day streak ·
			{child.analytics.solid_count} skills solid · {child.analytics.sets_completed} sets ·
			{Math.round(child.analytics.credit_minutes_total)} credited minutes</p>
		<div class="panel">
			<h2>Progress by skill</h2>
			<table>
				<thead><tr><th>Skill</th><th>Subject</th><th>Grade</th><th>Expectation</th>
					<th>State</th><th>Attempts</th><th>First-try</th></tr></thead>
				<tbody>
					{#each child.analytics.skills as row}
						<tr>
							<td>{row.skill.name}</td><td>{row.skill.subject}</td>
							<td>{row.skill.grade}</td><td>{row.skill.expectation}</td>
							<td><span class="chip {row.state}">{row.state}</span></td>
							<td>{row.attempts}</td>
							<td>{row.first_try_accuracy == null ? '—'
								: Math.round(row.first_try_accuracy * 100) + '%'}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		<div class="grid">
			<div class="panel">
				<h2>Daily goals</h2>
				<p class="muted">Default 30 minutes total. Raise toward
					30 per subject as the habit sticks. Credit is weighted
					frontier work — easy repeats stop counting.</p>
				<label>Math minutes <input type="number" bind:value={goalsForm.minutes_math} /></label>
				<label>Language minutes <input type="number" bind:value={goalsForm.minutes_language} /></label>
				<label>Days/week <input type="number" bind:value={goalsForm.days_per_week} /></label>
				<p><button class="primary" onclick={saveGoals}>Save goals</button></p>
				<h3>Recommend a set</h3>
				<div class="row">
					<select bind:value={recommendSkill}>
						<option value="">Pick a skill…</option>
						{#each child.analytics.skills as row}
							<option value={row.skill.slug}>{row.skill.name}</option>
						{/each}
					</select>
					<button onclick={() => recommend('parent')}>Recommend</button>
				</div>
				<h3>Reset PIN</h3>
				<div class="row">
					<input placeholder="New PIN" inputmode="numeric" bind:value={resetPin} />
					<button onclick={doResetPin}>Reset</button>
				</div>
			</div>
			<div class="panel">
				<h2>Reward store</h2>
				<table>
					<thead><tr><th>Reward</th><th>Price</th><th>≈ days of plans</th><th></th></tr></thead>
					<tbody>
						{#each rewards as r}
							<tr class="clickable" onclick={() => (rewardForm = { ...r })}>
								<td>{r.name}{#if !r.active} (off){/if}</td>
								<td>{r.price} 🪙</td><td>{r.days_of_plans}</td>
								<td><button onclick={(e) => { e.stopPropagation(); deleteReward(r.id); }}>Off</button></td>
							</tr>
						{/each}
					</tbody>
				</table>
				<h3>{rewardForm.id ? 'Edit' : 'New'} reward</h3>
				<label>Name <input bind:value={rewardForm.name} /></label>
				<label>Price (capers) <input type="number" bind:value={rewardForm.price} /></label>
				<label>Stock (-1 = unlimited) <input type="number" bind:value={rewardForm.stock} /></label>
				<label>Cooldown days <input type="number" bind:value={rewardForm.cooldown_days} /></label>
				<p class="row">
					<button class="primary" onclick={saveReward}>Save reward</button>
					{#if rewardForm.id}
						<button onclick={() => (rewardForm = { id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 })}>Cancel</button>
					{/if}
				</p>
			</div>
		</div>
	{/if}
	<div class="panel">
		<h2>Add a student</h2>
		<div class="row">
			<input placeholder="Name" bind:value={newStudent.display_name} />
			<input placeholder="Avatar emoji" bind:value={newStudent.avatar} style="width:6rem" />
			<input placeholder="PIN (4+ digits)" inputmode="numeric" bind:value={newStudent.pin} />
			{#if auth.me?.mode === 'janus'}
				<input placeholder="Janus sub (grant student role there first)" bind:value={newStudent.janus_sub} />
			{/if}
			<button class="primary" onclick={() => addStudent('parent')}>Create</button>
		</div>
	</div>

{:else if view === 'teacher' && teacherData}
	<h1>🍎 Teacher — class roster</h1>
	<div class="row">
		<label>Student
			<select bind:value={selectedChild}>
				{#each teacherData.students as c}<option value={c.id}>{c.avatar} {c.display_name}</option>{/each}
			</select>
		</label>
	</div>
	<table>
		<thead><tr><th>Student</th><th>Skills solid</th><th>Sets</th><th>Streak</th></tr></thead>
		<tbody>
			{#each teacherData.students as c}
				<tr class="clickable" onclick={() => (selectedChild = c.id)}>
					<td>{c.avatar} {c.display_name}</td>
					<td>{c.analytics.solid_count}</td>
					<td>{c.analytics.sets_completed}</td>
					<td>{c.analytics.streak}</td>
				</tr>
			{/each}
		</tbody>
	</table>
	{#if child}
		<div class="panel">
			<h2>{child.display_name} — coverage</h2>
			<table>
				<thead><tr><th>Skill</th><th>Grade</th><th>State</th><th>First-try</th></tr></thead>
				<tbody>
					{#each child.analytics.skills as row}
						<tr><td>{row.skill.name}</td><td>{row.skill.grade}</td>
							<td><span class="chip {row.state}">{row.state}</span></td>
							<td>{row.first_try_accuracy == null ? '—'
								: Math.round(row.first_try_accuracy * 100) + '%'}</td></tr>
					{/each}
				</tbody>
			</table>
			<h3>Assign a set</h3>
			<div class="row">
				<select bind:value={recommendSkill}>
					<option value="">Pick a skill…</option>
					{#each child.analytics.skills as row}
						<option value={row.skill.slug}>{row.skill.name}</option>
					{/each}
				</select>
				<button class="primary" onclick={() => recommend('teacher')}>Assign</button>
			</div>
		</div>
	{/if}
	<div class="panel">
		<h2>Add a student</h2>
		<div class="row">
			<input placeholder="Name" bind:value={newStudent.display_name} />
			<input placeholder="PIN (4+ digits)" inputmode="numeric" bind:value={newStudent.pin} />
			{#if auth.me?.mode === 'janus'}
				<input placeholder="Janus sub" bind:value={newStudent.janus_sub} />
			{/if}
			<button class="primary" onclick={() => addStudent('teacher')}>Create</button>
		</div>
	</div>

{:else if view === 'content'}
	<h1>✏️ Content admin</h1>
	<p class="muted">Skills and words. Edits land in the user layer;
		seed files stay untouched. Reload re-merges seed + overlay files.</p>
	<div class="row">
		<button onclick={async () => { await guard(async () => {
			const r = await post('/api/content/reload', {});
			notice = `Reloaded ${r.skills} skills, ${r.words} words.`;
			await loadContent();
		}); }}>Reload from files</button>
		<a class="btn" href="/api/content/export">Export overlay CSV</a>
	</div>
	<table>
		<thead><tr><th>Skill</th><th>Subject</th><th>Grade</th><th>Template</th><th>Prereqs</th></tr></thead>
		<tbody>
			{#each contentSkills as s}
				<tr class="clickable" onclick={() => (editSkill = { ...s })}>
					<td>{s.name}</td><td>{s.subject}</td><td>{s.grade}</td>
					<td>{s.template}</td><td>{s.prereqs.join(', ')}</td>
				</tr>
			{/each}
		</tbody>
	</table>
	{#if editSkill}
		<div class="panel">
			<h2>Edit {editSkill.slug}</h2>
			<label>Name <input bind:value={editSkill.name} /></label>
			<label>Template
				<select bind:value={editSkill.template}>
					{#each ['choice', 'entry-number', 'entry-word', 'match', 'number-line'] as t}
						<option value={t}>{t}</option>
					{/each}
				</select>
			</label>
			<label>Params (JSON)
				<textarea rows="3" value={JSON.stringify(editSkill.params)}
					onchange={(e) => { try { editSkill.params = JSON.parse(e.currentTarget.value); } catch { error = 'params is not valid JSON'; } }}></textarea>
			</label>
			<p class="row">
				<button class="primary" onclick={saveSkill}>Save</button>
				<button onclick={() => (editSkill = null)}>Cancel</button>
			</p>
		</div>
	{/if}
	<h2>Words ({contentWords.length})</h2>
	<div class="row">
		<input placeholder="word" bind:value={newWord.word} />
		<input type="number" bind:value={newWord.level} style="width:5rem" />
		<button onclick={async () => { await guard(async () => {
			await post('/api/content/words', newWord);
			newWord.word = '';
			await loadContent();
		}); }}>Add word</button>
	</div>
	<p class="muted">{contentWords.slice(0, 60).map((w) => w.word).join(', ')}…</p>

{:else if view === 'admin' && adminData}
	<h1>🛠️ Site admin</h1>
	<p class="muted">Mode: {adminData.mode} · roles: {adminData.roles.join(', ')}</p>
	<table>
		<thead><tr><th>Profile</th><th>Kind</th><th>Janus sub</th><th>Enabled</th><th></th></tr></thead>
		<tbody>
			{#each adminData.profiles as p}
				<tr>
					<td>{p.display_name}</td><td>{p.kind}</td><td>{p.janus_sub}</td>
					<td>{p.enabled ? 'yes' : 'no'}</td>
					<td><button onclick={async () => { await guard(async () => {
						await post(`/api/admin/profiles/${p.id}`, { enabled: !p.enabled });
						await loadAdmin();
					}); }}>{p.enabled ? 'Disable' : 'Enable'}</button></td>
				</tr>
			{/each}
		</tbody>
	</table>
{/if}

<style>
	.player { max-width: 760px; margin: 0 auto; }
	.prompt { font-size: 1.7rem; font-weight: 650; white-space: pre-wrap; margin: 1.2rem 0; }
	.choices { display: grid; grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); gap: 0.7rem; }
	.entry { font-size: 1.5rem; width: 12rem; text-align: center; }
	.progress { height: 8px; background: var(--panel-2); border-radius: 99px; overflow: hidden; }
	.progress div { height: 100%; background: var(--accent); transition: width .3s; }
	.feedback { margin-top: 1.2rem; padding: 1rem; border: 1px solid var(--border); border-radius: 12px; }
	.feedback.good { border-color: var(--good); }
	.line { width: 100%; height: 3rem; accent-color: var(--accent); }
	.line-value { font-size: 2.2rem; font-weight: 800; text-align: center; margin: 0.4rem; }
	.match { display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; margin-bottom: 1rem; }
	.match div { display: grid; gap: 0.6rem; align-content: start; }
	.match button.paired { border-color: var(--good); }
	.coins { font-size: 1.4rem; font-weight: 750; color: var(--accent); }
	label { display: grid; gap: 0.3rem; margin: 0.5rem 0; }
</style>
