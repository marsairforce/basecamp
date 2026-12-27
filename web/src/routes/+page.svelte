<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { api, post, put } from '../lib/api';
	import { auth, refreshMe, hasRole } from '../lib/auth.svelte';
	import AvatarPicker from '../lib/AvatarPicker.svelte';
	import SegmentedRadio from '../lib/SegmentedRadio.svelte';
	import PracticeChat from '../lib/PracticeChat.svelte';
	import Forum from '../lib/Forum.svelte';
	import { topoOrder, treeRows, allParentSlugs } from '../lib/skillTree';

	let view = $state('home');
	// Practice chat (dad chat): adult-initiated, ephemeral.
	let chatRoom = $state<any>(null);
	let incomingChats = $state<any[]>([]);
	let pairA = $state(0); let pairB = $state(0);
	async function pollChats() {
		if (!auth.me?.user || chatRoom) return;
		try { incomingChats = (await api('/api/chat/incoming')).rooms ?? []; } catch {}
	}
	async function startChat(studentId: number) {
		try { chatRoom = await post('/api/chat/start', { student_id: studentId }); view = 'chat'; }
		catch (e: any) { error = e.message; }
	}
	async function pairChat() {
		try {
			chatRoom = await post('/api/chat/pair',
				{ classroom_id: classroom.id, student_a: pairA, student_b: pairB });
			view = 'chat';
		} catch (e: any) { error = e.message; }
	}
	function openChat(room: any) { chatRoom = room; view = 'chat'; }
	function closeChat() { chatRoom = null; incomingChats = []; route(); }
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
	let kioskSubjects = $state<any[]>([]);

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
	let pinPos = $state<{ x: number; y: number } | null>(null);
	// Simplified Canada regions (own hand-drawn shapes, no external
	// tiles): recognizable outline, Hudson Bay bite, Arctic islands,
	// Atlantic provinces distinct, PEI visible. Duplicate names are
	// extra polygons for the same region (islands, Labrador).
	const MAP_REGIONS: [string, string][] = [
		['Yukon', '40,201 58,208 82,217 100,240 100,291 90,331 76,355 40,355'],
		['Northwest Territories', '100,240 117,211 150,198 200,193 252,205 303,221 355,214 390,227 390,355 235,355 175,347 125,323 100,291'],
		['Nunavut', '390,227 433,206 484,206 527,222 556,251 543,299 518,331 484,358 454,374 441,355 390,355'],
		['Northwest Territories', '183,169 209,137 248,131 239,163 200,176'],
		['Northwest Territories', '260,201 320,192 368,179 346,147 286,153 252,179'],
		['Nunavut', '527,288 560,281 556,254 522,256'],
		['Nunavut', '595,256 676,246 758,219 778,187 739,147 640,134 560,171 539,219'],
		['Nunavut', '527,104 572,72 618,41 700,28 778,46 739,78 640,96 556,107'],
		['Nunavut', '441,179 493,163 510,131 459,123 424,155'],
		['Nunavut', '338,131 390,115 407,99 355,96 320,110'],
		['British Columbia', '64,355 235,355 235,435 235,483 260,512 282,532 209,532 198,515 175,496 150,459 133,419 112,374 82,361'],
		['British Columbia', '165,502 183,512 200,525 207,540 193,544 173,529 162,512'],
		['Alberta', '235,355 320,355 320,532 282,532 260,512 244,483 235,435'],
		['Saskatchewan', '320,355 390,355 390,532 320,532'],
		['Manitoba', '390,355 441,355 454,374 467,411 476,443 459,483 450,532 390,532'],
		['Ontario', '450,532 459,483 476,443 493,406 518,416 539,432 560,438 589,486 601,532 612,569 634,597 620,616 590,624 595,633 578,642 552,650 557,629 562,604 556,586 538,573 510,549 480,542 450,539'],
		['Quebec', '589,486 601,435 612,379 606,331 652,318 713,355 732,377 765,443 778,483 758,512 720,527 706,556 688,597 664,600 634,597 618,574 606,524'],
		['Newfoundland and Labrador', '778,483 765,443 732,377 772,355 817,379 842,427 872,480 878,489 842,483'],
		['Newfoundland and Labrador', '836,554 872,568 921,556 917,532 884,517 860,504 840,527'],
		['New Brunswick', '706,556 739,561 765,551 774,569 778,585 758,590 739,598 716,574'],
		['Prince Edward Island', '770,568 791,566 807,571 803,586 783,587 770,583'],
		['Nova Scotia', '749,624 768,616 798,606 827,585 814,576 784,585 758,590 752,609'],
		['Nova Scotia', '814,585 831,580 826,564 809,568 812,578'],
	];
	const MAP_LAKES: [string, string][] = [
		['Superior', '476,561 510,551 538,563 527,571 493,568'],
		['Huron', '538,576 558,583 564,607 557,629 545,600'],
		['Erie', '552,651 589,644 596,638 578,651 556,657'],
		['Ontario', '586,626 623,620 626,631 595,633'],
		['Winnipeg', '424,507 433,475 429,454 420,483 422,502'],
		['Great Slave', '260,331 303,326 320,315 294,310 260,318'],
		['Great Bear', '209,267 244,256 252,262 226,272'],
	];
	// Lat/long grid lines in map space (labels for latlong skills).
	const MAP_GRID_LON: [string, number][] = [['140°W',52],['120°W',235],['100°W',407],['80°W',583],['60°W',830]];
	const MAP_GRID_LAT: [string, number][] = [['45°N',600],['50°N',515],['55°N',435],['60°N',355],['65°N',275],['70°N',195]];
	const LANDFORM_REGIONS: [string, string][] = [
		['Arctic Lowlands', '100,227 320,211 493,203 560,243 543,291 450,259 235,243 117,251'],
		['Innuitian Mountains', '320,131 450,115 560,104 700,30 778,51 700,94 493,123 364,147'],
		['Cordillera', '40,203 100,243 125,323 167,355 200,387 235,451 260,515 282,532 209,532 167,483 125,387 76,355 40,355'],
		['Prairies', '235,435 260,515 282,532 450,532 459,483 390,419 303,387 252,403'],
		['Canadian Shield', '390,355 441,355 454,374 493,403 535,427 583,483 606,515 583,566 510,549 459,515 441,451 407,403'],
		['Canadian Shield', '589,486 612,387 676,339 732,377 778,483 752,515 700,540 629,566 606,515'],
		['Great Lakes-St. Lawrence Lowlands', '552,646 595,629 629,618 664,592 700,566 720,527 676,574 618,600 560,628'],
		['Appalachians', '700,558 739,552 778,549 830,566 842,583 817,592 778,592 752,618 726,592 700,574'],
		['Appalachians', '778,483 830,483 866,507 917,540 878,566 836,554 842,515 817,486'],
	];
	const MAP_COLOURS = ['#e4572e', '#f2a541', '#7fb069', '#4d96ff', '#9b5de5', '#ef476f', '#06d6a0'];
	function mapClick(e: MouseEvent) {
		const r = (e.currentTarget as SVGSVGElement).getBoundingClientRect();
		pinPos = { x: Math.round(((e.clientX - r.left) / r.width) * 1000),
			y: Math.round(((e.clientY - r.top) / r.height) * 700) };
	}
	function regionTap(region: string) {
		if (matchSel) { matchPairs = { ...matchPairs, [matchSel]: region }; matchSel = null; }
	}
	let wordHidden = $state(false);
	let exactCase = $state(false);
	// typing module state
	let typePos = $state(0);
	let typeErrors = $state(0);
	let typeWrongAt = $state(-1);
	let typeFilled = $state<Record<number, boolean>>({}); // pos -> correct?
	let typeStart = $state(0);
	let pendingTyping = $state<{ wpm: number; typing_accuracy: number } | null>(null);
	let showKeyboard = $state(true);
	let typewriterSound = $state(
		typeof localStorage !== 'undefined' && localStorage.getItem('typewriter-sound') !== 'off');
	let audioCtx: AudioContext | null = null;
	const KEY_ROWS = ['1234567890', 'qwertyuiop', 'asdfghjkl;', 'zxcvbnm,.'];
	function typingFigure(it: any) {
		try { return JSON.parse(it?.figure || '{}'); } catch { return {}; }
	}
	function resetTyping(it: any) {
		typePos = 0; typeErrors = 0; typeWrongAt = -1; typeFilled = {};
		typeStart = 0; pendingTyping = null;
		showKeyboard = typingFigure(it).keyboard !== 'off';
	}
	// Synthesized typewriter: short filtered noise click per key,
	// bell ding at line end. No assets, low volume, mutable.
	function typeSound(kind: 'key' | 'wrong' | 'ding') {
		if (!typewriterSound || typeof window === 'undefined') return;
		try {
			audioCtx ??= new AudioContext();
			const ctx = audioCtx, t = ctx.currentTime;
			const gain = ctx.createGain();
			gain.gain.value = kind === 'ding' ? 0.08 : 0.05;
			gain.connect(ctx.destination);
			if (kind === 'ding') {
				const o = ctx.createOscillator();
				o.frequency.value = 2093; o.type = 'sine';
				gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.5);
				o.connect(gain); o.start(t); o.stop(t + 0.5);
			} else {
				const len = Math.floor(ctx.sampleRate * 0.03);
				const buf = ctx.createBuffer(1, len, ctx.sampleRate);
				const d = buf.getChannelData(0);
				for (let i = 0; i < len; i++) d[i] = (Math.random() * 2 - 1) * (1 - i / len);
				const src = ctx.createBufferSource(); src.buffer = buf;
				const f = ctx.createBiquadFilter();
				f.type = 'bandpass'; f.frequency.value = kind === 'wrong' ? 700 : 1800;
				src.connect(f); f.connect(gain); src.start(t);
			}
		} catch { /* sound is decoration, never break typing */ }
	}
	function toggleTypewriter() {
		typewriterSound = !typewriterSound;
		try { localStorage.setItem('typewriter-sound', typewriterSound ? 'on' : 'off'); } catch {}
		if (typewriterSound) typeSound('key');
	}
	async function typeKey(ch: string) {
		if (!item || item.kind !== 'typing' || feedback?.done) return;
		const fig = typingFigure(item);
		const target: string = fig.target || '';
		if (typePos >= target.length) return;
		if (!typeStart) typeStart = Date.now();
		const want = target[typePos];
		if (ch === want) {
			typeFilled = { ...typeFilled, [typePos]: true };
			typeWrongAt = -1; typePos += 1; typeSound('key');
		} else {
			typeErrors += 1; typeWrongAt = typePos; typeSound('wrong');
			if (fig.advance === 'allow-errors') {
				typeFilled = { ...typeFilled, [typePos]: false };
				typePos += 1;
			} else {
				setTimeout(() => { if (typeWrongAt === typePos) typeWrongAt = -1; }, 350);
				return;
			}
		}
		if (typePos >= target.length) {
			typeSound('ding');
			const text = target.split('').map((c, i) => typeFilled[i] === false ? '�' : c).join('');
			const ms = Date.now() - typeStart;
			const correctChars = target.length - Object.values(typeFilled).filter((v) => v === false).length;
			pendingTyping = {
				wpm: ms > 1000 ? (correctChars / 5) / (ms / 60000) : 0,
				typing_accuracy: correctChars / Math.max(1, correctChars + typeErrors)
			};
			await submit(JSON.stringify({ text, errors: typeErrors, ms }));
		}
	}
	function typingKeydown(e: KeyboardEvent) {
		if (e.metaKey || e.ctrlKey || e.altKey) return;
		if (e.key === 'Backspace') { e.preventDefault(); return; }
		if (e.key.length === 1) { e.preventDefault(); typeKey(e.key); }
	}
	let setResult = $state<any>(null);

	// student
	let home = $state<any>(null);
	let store = $state<any>(null);
	// Trail Check (arena diagnostic) + Pick anything table
	let arenaSubject = $state('mathematics');
	let arenaResult = $state<any>(null);
	let pickSubject = $state('all');
	let pickState = $state('all');
	let pickSearch = $state('');
	let pickShowMore = $state(false);
	let pickSort = $state('frontier');
	let pickSortDir = $state(1);
	// Backpack hiking: pack sets, mixed questions, jars persist.
	let packSkills = $state<string[]>([]);
	let packMinutes = $state(30);
	let backpackResult = $state<any>(null);
	let jarNotice = $state('');
	function togglePack(slug: string) {
		packSkills = packSkills.includes(slug)
			? packSkills.filter((x) => x !== slug) : [...packSkills, slug];
	}
	// Pack options: frontier skills in the parent's subjects, plus
	// anything already packed for you (open jars / assigned / plan)
	// even if the frontier filter would hide it — a packed card must
	// always be visible so it can be tapped back out.
	function packOptions() {
		const subjects = home?.backpack?.subjects ?? [];
		return (home?.pick_anything ?? []).filter((sk: any) =>
			packSkills.includes(sk.slug)
			|| (sk.appropriate && subjects.includes(sk.subject)));
	}
	function packJar(slug: string) {
		return (home?.backpack?.jars ?? []).find((j: any) => j.skill === slug);
	}
	function packReason(slug: string) {
		if (packJar(slug)) return '🫙 open jar';
		if ((home?.recommended ?? []).some((r: any) => r.skill.slug === slug))
			return '⭐ assigned';
		if ((home?.plan ?? []).some((pl: any) => pl.skill.slug === slug))
			return '🗓️ today’s plan';
		return '';
	}
	async function startBackpack(skills?: string[]) {
		await guard(async () => {
			const data = await post('/api/student/backpack/start', {
				skills: skills ?? packSkills, minutes: packMinutes });
			playing = { backpack: true, sessionId: data.session_id,
				goalMinutes: data.goal_minutes, weighted: data.weighted_minutes,
				answered: data.answered, jars: data.jars,
				skill: data.next.skill, items: [data.next.item], jar: data.next.jar };
			idx = 0; results = []; feedback = null; tries = 0; jarNotice = '';
			entry = ''; matchPairs = {}; matchSel = null; pinPos = null; wordHidden = false;
			resetTyping(data.next.item);
			itemStart = Date.now();
			if (data.next.item?.kind === 'number-line') {
				lineValue = Math.round((data.next.item.line_min + data.next.item.line_max) / 2);
			}
			view = 'player';
		});
	}
	async function endBackpack() {
		if (!playing?.backpack) return;
		await guard(async () => {
			backpackResult = await post('/api/student/backpack/end',
				{ session_id: playing.sessionId });
			playing = null;
			view = 'backpack-result';
		});
	}
	function pickRows() {
		let rows = (home?.pick_anything ?? []).filter((r: any) =>
			(pickShowMore || r.appropriate)
			&& (pickSubject === 'all' || r.subject === pickSubject)
			&& (pickState === 'all' || r.state === pickState
				|| (pickState === 'learning' && ['practising','introduced','shaky'].includes(r.state)))
			&& (!pickSearch || r.name.toLowerCase().includes(pickSearch.toLowerCase())));
		const key = (r: any) => pickSort === 'name' ? r.name
			: pickSort === 'subject' ? r.subject
			: pickSort === 'state' ? r.state
			: pickSort === 'best' ? (r.best_accuracy ?? -1)
			: (r.appropriate ? 0 : 1);
		return rows.sort((a: any, b: any) => {
			const ka = key(a), kb = key(b);
			return (ka < kb ? -1 : ka > kb ? 1 : a.name.localeCompare(b.name)) * pickSortDir;
		});
	}
	function pickSortBy(col: string) {
		if (pickSort === col) pickSortDir = -pickSortDir;
		else { pickSort = col; pickSortDir = 1; }
	}
	function subjectLabel(slug: string) {
		const sub = (home?.subjects ?? []).find((x: any) => x.slug === slug);
		return sub ? `${sub.icon} ${sub.name}` : slug;
	}
	function arenaSeries(runs: any[]) {
		const by: Record<string, any[]> = {};
		for (const r of runs ?? []) (by[r.subject] ??= []).push(r);
		return Object.entries(by).map(([subject, rs]) => ({ subject, runs: rs }));
	}
	function arenaPoints(rs: any[]) {
		const t0 = Math.min(...rs.map((r: any) => r.finished_at));
		const t1 = Math.max(...rs.map((r: any) => r.finished_at), t0 + 86400);
		return rs.map((r: any) => ({
			...r,
			x: 40 + ((r.finished_at - t0) / (t1 - t0)) * 520,
			y: 170 - (r.level / 12.5) * 150,
			yLo: 170 - (r.band_low / 12.5) * 150,
			yHi: 170 - (r.band_high / 12.5) * 150
		}));
	}

	// parent / teacher
	let parentData = $state<any>(null);
	let teacherData = $state<any>(null);
	let selectedChild = $state<number>(0);
	let goalsForm = $state({ minutes_math: 15, minutes_language: 15, days_per_week: 5, backpack_minutes: 30 });
	let goalSubjects = $state<Record<string, number>>({ mathematics: 15, language: 15 });
	let subjectRecords = $state<any[]>([]);
	let rewards = $state<any[]>([]);
	let rewardForm = $state<any>({ id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 });
	// Parent levels: dashboard -> add-child / reward detail /
	// reward edit, instead of forms piled under the dashboard.
	let parentLevel = $state<'home' | 'add-child' | 'reward' | 'reward-edit' | 'reward-new'>('home');
	let detailRewardId = $state(0);
	const detailReward = $derived(rewards.find((r: any) => r.id === detailRewardId) ?? null);
	let newStudent = $state({ display_name: '', avatar: '🦊', pin: '', janus_sub: '' });
	let unlinked = $state<any[]>([]);
	let recommendSkill = $state('');
	let coverageSubject = $state('all');
	let showUnseen = $state(false);
	let resetPin = $state('');

	// classrooms / invites / people linking. Every loader here
	// soft-fails into an *_error note so the rest of the parent /
	// teacher view (and the standalone demo) keeps working when
	// these endpoints are unavailable.
	let classrooms = $state<any[]>([]);
	let classroomsError = $state('');
	let classroom = $state<any>(null); // detail {id,name,…,students:[…]}
	// Teacher levels (breadcrumbs): list → classroom → student,
	// with add/edit student as its own level. The hash carries
	// the level (#teacher/classroom/3/student/7/edit/parent)
	// so back button and deep links work.
	let teacherLevel = $state<'list' | 'new-classroom' | 'classroom' | 'edit-classroom' | 'student' | 'add-student' | 'edit-student'>('list');
	let teacherTab = $state<'student' | 'parent'>('student');
	let newClassroomName = $state('');
	let schoolYears = $state<any[]>([]);
	let newClassroomYear = $state(0);
	let classroomTab = $state<'current' | 'previous'>('current');
	let classroomYearFilter = $state(0); // 0 = all years
	let classroomForm = $state({ name: '', description: '',
		google_classroom_url: '', floor: '', room_number: '', school_year_id: 0, school_id: 0 });
	let mySchools = $state<any[]>([]);
	let newClassroomSchool = $state(0);
	let yearForm = $state<any>({ id: 0, label: '', starts_on: '', ends_on: '' });
	let editStudentForm = $state({ display_name: '', avatar: '🦊' });
	let linkStudentSub = $state(''); // Janus account to bind (link later)
	let rosterAddId = $state(0); // existing roster student to add
	let rosterStudentId = $state(0); // selected student in detail
	let classStudentPath = $state<'unlinked' | 'create' | 'username' | 'email'>('unlinked');
	let classStudentForm = $state(
		{ display_name: '', avatar: '🦊', username: '', email: '', pin: '', janus_sub: '' });
	let parentPath = $state<'known' | 'username' | 'email'>('known');
	let parentForm = $state({ sub: '', username: '', email: '', display_name: '' });
	// Set after a parent is linked/invited in the Parent tab:
	// drives the success state with its 'Add another parent'
	// loop button. A student can have several parents, so
	// adding one is a repeatable step, not a finish line.
	let parentAdded = $state('');
	let parentAddedFor = $state(0); // roster student it belongs to
	let knownParents = $state<any[]>([]);
	let parentsError = $state('');
	let invites = $state<any[]>([]);
	let invitesError = $state('');
	// The one-time invite link: held in memory only, shown once
	// after creation, gone on dismiss/reload (the invites table
	// deliberately never carries the link again).
	let lastInvite = $state<any>(null);
	let inviteCopied = $state(false);
	let parentChildPath = $state<'create' | 'username' | 'email'>('create');
	// Invite-only fields; the common student details (name,
	// avatar, PIN) live in newStudent above, shared by every
	// add-a-child mode so switching modes keeps what was typed.
	let parentInviteForm = $state({ username: '', email: '' });

	// Invite claim: ?invite=TOKEN is stashed in sessionStorage and
	// stripped from the URL on load, so it survives the Janus
	// login redirect in this tab without lingering in history.
	const INVITE_KEY = 'basecamp_invite_token';
	let pendingInvite = $state(false);
	let claimError = $state('');

	// content: left tabs Skills | Words | Templates, levels
	// inside each (#content/skills/<slug>/edit). Teacher/parent
	// read + preview; content_admin/site_admin write.
	let contentSkills = $state<any[]>([]);
	let contentWords = $state<any[]>([]);
	let contentTemplates = $state<any[]>([]);
	let detailSubjectSlug = $state('');
	const detailSubject = $derived(subjectRecords.find((x: any) => x.slug === detailSubjectSlug) ?? null);
	let subjectForm = $state<any>(null);
	let curriculumEntries = $state<any[]>([]);
	let detailCurriculumId = $state(0);
	const detailCurriculum = $derived(curriculumEntries.find(
		(x: any) => x.id === detailCurriculumId) ?? null);
	let curriculumForm = $state<any>(null);
	// Province picker: education is provincial in Canada.
	// Remembered per device; Ontario is the seeded default.
	const JURISDICTIONS = ['Ontario', 'Alberta', 'British Columbia', 'Manitoba',
		'New Brunswick', 'Newfoundland and Labrador', 'Nova Scotia',
		'Prince Edward Island', 'Quebec', 'Saskatchewan',
		'Northwest Territories', 'Nunavut', 'Yukon'];
	let jurisdiction = $state('Ontario');
	try { jurisdiction = localStorage.getItem('basecamp_jurisdiction') || 'Ontario'; } catch { /* noop */ }
	function setJurisdiction(j: string) {
		jurisdiction = j;
		try { localStorage.setItem('basecamp_jurisdiction', j); } catch { /* noop */ }
	}
	const visibleCurriculum = $derived(curriculumEntries.filter(
		(e: any) => e.jurisdiction === jurisdiction));
	let contentTab = $state<'skills' | 'subjects' | 'curriculum' | 'words' | 'templates'>('skills');
	let contentLevel = $state('list');
	let detailSkillSlug = $state('');
	const detailSkill = $derived(contentSkills.find((x: any) => x.slug === detailSkillSlug) ?? null);
	let detailTemplateId = $state('');
	const detailTemplate = $derived(contentTemplates.find((x: any) => x.id === detailTemplateId) ?? null);
	let detailWord = $state('');
	const detailWordRow = $derived(contentWords.find((x: any) => x.word === detailWord) ?? null);
	const canWriteContent = $derived(hasRole('content_admin') || hasRole('site_admin'));
	// Skills table: flat (sortable; default prerequisite-
	// topological) or foldable prerequisite tree.
	let skillViewMode = $state<'flat' | 'tree'>('flat');
	let skillSortKey = $state('');
	let skillSortDir = $state<1 | -1>(1);
	let collapsedSkills = $state<Set<string>>(new Set());
	const sortedSkills = $derived.by(() => {
		if (!skillSortKey) return topoOrder(contentSkills);
		const val = (x: any) => skillSortKey === 'prereqs' ? x.prereqs.length
			: skillSortKey === 'template' ? x.template_label
			: x[skillSortKey];
		return [...contentSkills].sort((a, b) => {
			const [va, vb] = [val(a), val(b)];
			const c = typeof va === 'number' ? va - vb
				: String(va ?? '').localeCompare(String(vb ?? ''));
			return c * skillSortDir || a.name.localeCompare(b.name);
		});
	});
	const skillTree = $derived(treeRows(contentSkills, collapsedSkills));
	// Skill form: generated from the template's parameter schema.
	let skillForm = $state<any>(null);
	const formTemplate = $derived(contentTemplates.find(
		(t: any) => t.id === skillForm?.template_id) ?? null);
	// Preview: same generator students get, answers toggleable.
	let previewItems = $state<any[]>([]);
	let previewShowAnswers = $state(true);
	let previewFor = $state('');
	let newWord = $state({ word: '', level: 1, kind: 'sight', hint: '' });
	let adminData = $state<any>(null);

	// settings (site admin): left tabs, hash deep-links
	// (#settings/profiles, #settings/database)
	let settingsTab = $state('profiles');
	// Admin surfaces share the taxonomy panels but are distinct
	// places: Board admin creates schools in their board, School
	// admin hires teachers into their school, Settings is the
	// site admin's everything view.
	let adminSurface = $state<'settings' | 'board' | 'school'>('settings');
	let hirePath = $state<'known' | 'username' | 'email'>('known');
	let hireForm = $state<any>({ sub: '', username: '', email: '',
		display_name: '', school_id: 0, is_primary: false });
	// taxonomy admin (boards/schools/holidays)
	let boards = $state<any[]>([]);
	let schools = $state<any[]>([]);
	let taxonomyPeople = $state<any>({ people: [], teacher_schools: [], board_admins: [], school_admins: [] });
	// Tombstone fields, same block for board and school:
	// name, slug (blank = derive from name), description,
	// city/address, phone, email, website.
	// Dice pip layouts in a 3x4 grid (x: 0..2, y: 0..3);
	// 1-6 are the standard faces, 7-10 extend them for d10.
	const DICE_PIPS: Record<number, [number, number][]> = {
		1: [[1, 1.5]],
		2: [[0, 0], [2, 3]],
		3: [[0, 0], [1, 1.5], [2, 3]],
		4: [[0, 0], [2, 0], [0, 3], [2, 3]],
		5: [[0, 0], [2, 0], [1, 1.5], [0, 3], [2, 3]],
		6: [[0, 0], [2, 0], [0, 1.5], [2, 1.5], [0, 3], [2, 3]],
		7: [[0, 0], [2, 0], [1, 0.75], [0, 1.5], [2, 1.5], [0, 3], [2, 3]],
		8: [[0, 0], [2, 0], [0, 1], [2, 1], [0, 2], [2, 2], [0, 3], [2, 3]],
		9: [[0, 0], [1, 0], [2, 0], [0, 1.5], [1, 1.5], [2, 1.5], [0, 3], [1, 3], [2, 3]],
		10: [[0, 0], [2, 0], [0, 1], [1, 1], [2, 1], [0, 2], [1, 2], [2, 2], [0, 3], [2, 3]],
	};
	const blankBoard = () => ({ id: 0, name: '', slug: '', description: '',
		city: '', address: '', phone: '', email: '', website: '' });
	const blankSchool = (board_id = 0) => ({ id: 0, board_id, name: '', slug: '',
		description: '', city: '', address: '', phone: '', email: '', website: '' });
	let boardForm = $state<any>(blankBoard());
	let schoolForm = $state<any>(blankSchool());
	let selectedBoardId = $state(0); // schools list filtered to one board
	// Admin levels (fleet pattern): list -> read-only detail ->
	// edit, New as its own screen; hash carries the level
	// (#board-admin/schools/3/edit) so back/deep links work.
	// No add/edit form sits under a list table any more.
	let adminLevel = $state('list');
	let detailBoardId = $state(0);
	let detailSchoolId = $state(0);
	let detailClosureId = $state(0);
	let detailYearId = $state(0);
	let detailProfileId = $state(0);
	const detailBoard = $derived(boards.find((b: any) => b.id === detailBoardId) ?? null);
	const detailSchool = $derived(schools.find((x: any) => x.id === detailSchoolId) ?? null);
	let closures = $state<any[]>([]);
	const detailClosure = $derived(closures.find((c: any) => c.id === detailClosureId) ?? null);
	const detailYear = $derived(schoolYears.find((y: any) => y.id === detailYearId) ?? null);
	const detailProfile = $derived(adminData?.profiles?.find((x: any) => x.id === detailProfileId) ?? null);
	let scopeForm = $state<any>({ role: 'board_admin', sub: '', username: '', board_id: 0, school_id: 0 });
	let closureYearId = $state(0);
	let closureForm = $state<any>({ id: 0, school_year_id: 0, board_id: 0, school_id: 0,
		name: '', kind: 'pa', starts_on: '', ends_on: '' });
	let calendar = $state<any>(null);
	// assign picker filters (adults only; nominal grade never
	// reaches student payloads)
	let assignSubject = $state('all');
	let assignMinGrade = $state(1);
	let assignMaxGrade = $state(12);
	let assignShowAll = $state(false);
	let assignForChild = $state(0);

	// database backend wizard (mirrors Bandscope's Settings panel):
	// test + migrate, then show the env lines to copy; the app
	// never writes .env. Sessions do not migrate; student PINs do.
	let backendStatus = $state<any>(null);
	let backendBusy = $state('');
	let backendError = $state('');
	let backendTestResult = $state<any>(null);
	let backendResult = $state<any>(null);
	let backendReveal = $state(false);
	let backendCopied = $state(false);
	let backendForm = $state({
		kind: 'postgres' as 'postgres' | 'sqlite',
		host: 'host.docker.internal',
		port: 5432,
		database: 'app_dev',
		// Dedicated schema inside the database, for shared-database
		// deployments (e.g. database app_dev, schema basecamp).
		// Basecamp only ever inspects/wipes inside this schema.
		// Blank = public.
		schema: 'basecamp',
		username: 'basecamp',
		password: '',
		sqlite_path: '/app/db/basecamp.db'
	});
	let backendWipe = $state(false);
	let backendConfirm = $state('');

	const item = $derived(playing?.items?.[idx]);

	function captureInviteToken() {
		try {
			const u = new URL(location.href);
			const t = u.searchParams.get('invite');
			if (t) {
				sessionStorage.setItem(INVITE_KEY, t);
				u.searchParams.delete('invite');
				history.replaceState(null, '', u.pathname + u.search + u.hash);
			}
			pendingInvite = !!sessionStorage.getItem(INVITE_KEY);
		} catch { /* storage unavailable: claim just won't persist */ }
	}
	// Claim a stashed invite when signed in as a real (non-PIN)
	// account. Runs on load (covers returning from Janus login)
	// and after a standalone demo login. A no-access account can
	// still claim — that may be exactly what grants the link.
	async function tryClaimInvite() {
		let token = '';
		try { token = sessionStorage.getItem(INVITE_KEY) || ''; } catch { /* noop */ }
		if (!token || !auth.me?.user || auth.me.user.auth_method === 'pin') return;
		try {
			const r = await post('/api/invites/claim', { token });
			try { sessionStorage.removeItem(INVITE_KEY); } catch { /* noop */ }
			pendingInvite = false;
			claimError = '';
			notice = `Invite claimed — you are linked as ${r.role}.` +
				(r.student_id ? ' The student is on your list below.' : '') +
				' If the role itself is missing, a Janus admin still has to grant it there.';
			await refreshMe();
		} catch (e: any) {
			// Keep the token: the banner offers a retry / dismiss
			// instead of silently dropping someone's invite.
			claimError = e.message;
		}
	}
	function dismissInvite() {
		try { sessionStorage.removeItem(INVITE_KEY); } catch { /* noop */ }
		pendingInvite = false;
		claimError = '';
	}

	onMount(async () => {
		captureInviteToken();
		setInterval(pollChats, 3000);
		await refreshMe();
		await tryClaimInvite();
		const claimNotice = notice;
		await route();
		if (claimNotice) notice = claimNotice;
		window.addEventListener('hashchange', () => {
			if (location.hash === '#parent') parentLevel = 'home';
			if (location.hash.startsWith('#content')
					&& auth.me?.user?.auth_method !== 'pin') {
					if (view === 'content' && contentSkills.length) syncContentFromHash();
					else loadContent();
				}
			// Deep links into admin surfaces, e.g.
			// #board-admin/schools, #school-admin/teachers,
			// #settings/database.
			if ((location.hash.startsWith('#settings')
					|| location.hash.startsWith('#board-admin')
					|| location.hash.startsWith('#school-admin'))
				&& auth.me?.user?.auth_method !== 'pin') {
				const target = adminHashTarget();
				if (target) loadAdmin(target.surface, target.tab);
			} else if (location.hash.startsWith('#teacher')
				&& (hasRole('teacher') || hasRole('site_admin') || hasRole('board_admin') || hasRole('school_admin'))
				&& auth.me?.user?.auth_method !== 'pin') {
				if (view === 'teacher' && teacherData) syncTeacherFromHash();
				else loadTeacher();
			}
		});
		try {
			const p = await api('/api/profiles/picker');
			picker = p.profiles;
			const k = await api('/api/kiosk/skills');
			kioskSkills = k.skills;
			const ks = await api('/api/kiosk/subjects');
			kioskSubjects = ks.subjects;
		} catch (e: any) { error = e.message; }
	});

	// Returns the view loader's promise so callers that must keep
	// a notice alive across the load (invite claim) can await it;
	// everyone else fire-and-forgets as before.
	function route(): Promise<void> | undefined {
		if (!auth.me?.user) { view = 'home'; return; }
		if (!auth.me.has_access) { view = 'noaccess'; return; }
		if (hasRole('student') && auth.me.user.auth_method === 'pin') return loadStudent();
		else if (hasRole('parent')) return loadParent();
		else if (hasRole('teacher')) return loadTeacher();
		else if (hasRole('content_admin')) return loadContent();
		else if (hasRole('site_admin') || hasRole('board_admin') || hasRole('school_admin')) {
			// Honour an admin deep link on first load; otherwise
			// land on the most specific surface the roles allow.
			const target = adminHashTarget();
			if (target) return loadAdmin(target.surface, target.tab);
			if (hasRole('board_admin') && !hasRole('site_admin'))
				return loadAdmin('board', 'boards');
			if (hasRole('school_admin') && !hasRole('site_admin'))
				return loadAdmin('school', 'schools');
			return loadAdmin('settings', 'profiles');
		}
		else if (hasRole('student')) return loadStudent();
		else view = 'home';
	}

	// Multi-role view switcher: every view the roles allow
	// (site_admin reaches all surfaces, as in the middleware).
	// A PIN session never gets a switcher — student only.
	const switcherViews = $derived.by(() => {
		if (!auth.me?.user || !auth.me.has_access) return [];
		if (auth.me.user.auth_method === 'pin') return [];
		const site = hasRole('site_admin');
		const views: { id: string; label: string }[] = [];
		if (site || hasRole('student')) views.push({ id: 'student', label: '🧒 Student' });
		if (site || hasRole('parent')) views.push({ id: 'parent', label: '👨‍👩‍👧 Parent' });
		if (site || hasRole('teacher')) views.push({ id: 'teacher', label: '🍎 Teacher' });
		if (site || hasRole('content_admin') || hasRole('teacher') || hasRole('parent'))
			views.push({ id: 'content', label: '✏️ Content' });
		if (site || hasRole('board_admin'))
			views.push({ id: 'board', label: '🏛️ Board admin' });
		if (site || hasRole('school_admin'))
			views.push({ id: 'school', label: '🏫 School admin' });
		if (site) views.push({ id: 'settings', label: '🛠️ Settings' });
		return views.length > 1 ? views : [];
	});
	function switchView(id: string) {
		if (id === 'student') loadStudent();
		else if (id === 'parent') { parentLevel = 'home'; loadParent(); }
		else if (id === 'teacher') {
			if (!location.hash.startsWith('#teacher')) location.hash = 'teacher';
			loadTeacher();
		}
		else if (id === 'content') { history.pushState(null, '', '#content/skills'); loadContent(); }
		else if (id === 'board') { history.pushState(null, '', '#board-admin/boards'); loadAdmin('board', 'boards'); }
		else if (id === 'school') { history.pushState(null, '', '#school-admin/schools'); loadAdmin('school', 'schools'); }
		else if (id === 'settings') { history.pushState(null, '', '#settings/profiles'); loadAdmin('settings', 'profiles'); }
	}
	function adminHashTarget(): { surface: 'settings' | 'board' | 'school'; tab: string } | null {
		const h = location.hash;
		const tab = (allowed: string[], fallback: string) =>
			allowed.find((t) => h.includes(t)) ?? fallback;
		if (h.startsWith('#board-admin') && (hasRole('board_admin') || hasRole('site_admin')))
			return { surface: 'board', tab: tab(['boards', 'schools', 'holidays'], 'boards') };
		if (h.startsWith('#school-admin') && (hasRole('school_admin') || hasRole('site_admin')))
			return { surface: 'school',
				tab: h.includes('teachers') ? 'schools'
					: tab(['schools', 'classrooms', 'holidays'], 'schools') };
		if (h.startsWith('#settings')) {
			if (hasRole('site_admin')) return { surface: 'settings',
				tab: tab(['profiles', 'boards', 'schools', 'holidays', 'school-years', 'database'], 'profiles') };
			// Legacy taxonomy links for scoped admins land on
			// their own surface, not a site-only Settings wall.
			if (h.includes('boards') && hasRole('board_admin'))
				return { surface: 'board', tab: 'boards' };
			if (hasRole('school_admin')) return { surface: 'school', tab: 'schools' };
			if (hasRole('board_admin')) return { surface: 'board', tab: 'schools' };
		}
		return null;
	}
	async function loadUnlinked(role: 'parent' | 'teacher') {
		if (auth.me?.mode !== 'janus') { unlinked = []; return; }
		try {
			const r = await api(`/api/${role}/unlinked-students`);
			unlinked = r.students;
		} catch { unlinked = []; }
	}
	function pickUnlinked(sub: string) {
		const u = unlinked.find((x) => x.sub === sub);
		if (!u) return;
		newStudent.janus_sub = u.sub;
		if (!newStudent.display_name) newStudent.display_name = u.display_name || u.username || '';
	}

	async function guard(fn: () => Promise<void>) {
		error = ''; notice = '';
		try { await fn(); } catch (e: any) {
			error = e.message;
			// The error panel sits at the top of the page; a
			// failure deep in a form must not read as silence.
			await tick();
			document.getElementById('page-error')
				?.scrollIntoView({ behavior: 'smooth', block: 'center' });
		}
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
			await tryClaimInvite();
			const claimNotice = notice;
			await route();
			if (claimNotice) notice = claimNotice;
		});
	}

	// ----- player -----
	async function startSet(skillSlug: string | null, kiosk: boolean, source = 'self', recommendationId = 0) {
		await guard(async () => {
			const body: any = kiosk && !skillSlug
				? { subject: kioskSubject, level: kioskLevel, count: kioskCount }
				: { skill: skillSlug, count: 10 };
			const data = await post(kiosk ? '/api/kiosk/start' : '/api/set/start', body);
			playing = { ...data, kiosk, source, recommendationId };
			idx = 0; results = []; feedback = null; tries = 0;
			setResult = null; entry = ''; matchPairs = {}; matchSel = null; pinPos = null;
			wordHidden = false;
			resetTyping(data.items[0]);
			itemStart = Date.now();
			if (data.items[0]?.kind === 'number-line') {
				lineValue = Math.round((data.items[0].line_min + data.items[0].line_max) / 2);
			}
			view = 'player';
		});
	}

	async function startArena() {
		await guard(async () => {
			const data = await post('/api/student/arena/start', { subject: arenaSubject });
			playing = { arena: true, runToken: data.run_token, subject: data.subject,
				skill: { name: '🧭 Trail Check' }, items: [data.item],
				asked: data.asked, total: data.total };
			idx = 0; results = []; feedback = null; tries = 0;
			arenaResult = null; entry = ''; matchPairs = {}; matchSel = null; pinPos = null;
			resetTyping(data.item);
			itemStart = Date.now();
			if (data.item?.kind === 'number-line') {
				lineValue = Math.round((data.item.line_min + data.item.line_max) / 2);
			}
			view = 'player';
		});
	}

	async function submit(response: string) {
		if (playing?.arena) {
			if (!item || feedback?.done) return;
			await guard(async () => {
				const graded = await post('/api/student/arena/answer', {
					run_token: playing.runToken, item_token: item.token, response });
				feedback = { ...graded, done: true };
				playing = { ...playing, next: graded };
			});
			return;
		}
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
					misconception: graded.misconception || '',
					wpm: pendingTyping?.wpm ?? 0,
					typing_accuracy: pendingTyping?.typing_accuracy ?? 0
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
		if (playing?.backpack) {
			const last = results[results.length - 1];
			await guard(async () => {
				const data = await post('/api/student/backpack/answer', {
					session_id: playing.sessionId, skill: playing.skill.slug,
					result: last });
				jarNotice = data.completed_jar
					? `🫙 Jar complete: ${data.completed_jar.name}!` +
						(data.completed_jar.coins_earned ? ` +${data.completed_jar.coins_earned} capers 🪙` : '')
					: '';
				feedback = null; tries = 0; entry = ''; matchPairs = {};
				matchSel = null; pinPos = null; wordHidden = false;
				if (data.goal_reached || !data.next) {
					backpackResult = data;
					playing = null;
					view = 'backpack-result';
					return;
				}
				playing = { ...playing, weighted: data.weighted_minutes,
					answered: data.answered, jars: data.jars,
					skill: data.next.skill, items: [data.next.item], jar: data.next.jar };
				idx = 0;
				resetTyping(data.next.item);
				itemStart = Date.now();
				if (data.next.item?.kind === 'number-line') {
					lineValue = Math.round((data.next.item.line_min + data.next.item.line_max) / 2);
				}
			});
			return;
		}
		if (playing?.arena) {
			const graded = playing.next;
			feedback = null; tries = 0; entry = ''; matchPairs = {}; matchSel = null; pinPos = null;
			if (graded.done) {
				arenaResult = graded.result;
				if (home) home = { ...home, arena_runs: graded.runs };
				playing = null;
				view = 'arena-result';
				return;
			}
			playing = { ...playing, runToken: graded.run_token, items: [graded.item],
				asked: graded.asked, total: graded.total, next: null };
			idx = 0;
			resetTyping(graded.item);
			itemStart = Date.now();
			if (graded.item?.kind === 'number-line') {
				lineValue = Math.round((graded.item.line_min + graded.item.line_max) / 2);
			}
			return;
		}
		feedback = null; tries = 0; entry = ''; matchPairs = {}; matchSel = null; pinPos = null;
		wordHidden = false;
		if (idx + 1 < playing.items.length) {
			idx += 1;
			resetTyping(item);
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
			const tw = results.filter((r) => r.wpm > 0);
			setResult = {
				kiosk: true,
				typing_wpm: tw.length ? tw.reduce((a, r) => a + r.wpm, 0) / tw.length : 0,
				typing_accuracy: tw.length ? tw.reduce((a, r) => a + r.typing_accuracy, 0) / tw.length : 0,
				score: Math.round((correct / Math.max(1, results.length)) * 100),
				correct, total: results.length
			};
			view = 'result';
			return;
		}
		await guard(async () => {
			setResult = await post('/api/set/complete', {
				skill: playing.skill.slug, results,
				source: playing.source ?? 'self',
				recommendation_id: playing.recommendationId || undefined
			});
			setResult.correct = correct;
			setResult.total = results.length;
			view = 'result';
			await refreshMe();
		});
	}

	function cancelSet() {
		// Cancel any time, like the original Math Capers menu button.
		// Backpack jars keep their partial progress either way.
		if (playing?.backpack) { endBackpack(); return; }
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
			packSkills = home.backpack?.default_pack ?? [];
			packMinutes = home.backpack?.goal_minutes ?? 30;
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
			try { subjectRecords = (await api('/api/content/subjects')).subjects; }
			catch { subjectRecords = []; }
			if (parentData.children.length && !selectedChild) {
				selectedChild = parentData.children[0].id;
			}
			await loadRewards();
			await loadUnlinked('parent');
			await loadInvites();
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
			await post('/api/parent/goals', { student_id: selectedChild, ...goalsForm,
				minutes_math: goalSubjects['mathematics'] ?? 0,
				minutes_language: goalSubjects['language'] ?? 0,
				subjects: goalSubjects });
			notice = 'Goals saved.';
		});
	}
	async function saveReward() {
		await guard(async () => {
			const body = { student_id: selectedChild, name: rewardForm.name,
				price: Number(rewardForm.price), stock: Number(rewardForm.stock),
				cooldown_days: Number(rewardForm.cooldown_days) };
			let id = rewardForm.id;
			if (id) await put(`/api/parent/rewards/${id}`, body);
			else id = (await post('/api/parent/rewards', body)).id ?? 0;
			rewardForm = { id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 };
			await loadRewards();
			detailRewardId = id;
			parentLevel = id ? 'reward' : 'home';
			notice = 'Reward saved.';
		});
	}
	async function deleteReward(id: number) {
		await guard(async () => {
			await api(`/api/parent/rewards/${id}`, { method: 'DELETE' });
			await loadRewards();
			if (detailRewardId === id) { detailRewardId = 0; parentLevel = 'home'; }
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
			const r = await post(`/api/${role}/students`, newStudent);
			newStudent = { display_name: '', avatar: '🦊', pin: '', janus_sub: '' };
			notice = r.linked === false && auth.me?.mode === 'janus'
				? 'Student saved. Link their Janus account (grant the student role there first) before the PIN can log in.'
				: 'Student saved. They can log in with their PIN on this device (it is now remembered here).';
			if (role === 'parent') { parentLevel = 'home'; await loadParent(); } else await loadTeacher();
		});
	}
	async function doResetPin(role: 'parent' | 'teacher' = 'parent') {
		await guard(async () => {
			await post(`/api/${role}/reset-pin`, { student_id: selectedChild, pin: resetPin });
			resetPin = '';
			notice = 'PIN reset; old PIN sessions were signed out.';
		});
	}
	async function recommend(role: 'parent' | 'teacher') {
		await guard(async () => {
			await post(role === 'parent' ? '/api/parent/recommend' : '/api/teacher/assign', {
				student_id: selectedChild, skill: recommendSkill, note: '',
				classroom_id: role === 'teacher' ? (classroom?.id ?? undefined) : undefined
			});
			notice = 'Assigned — it is on their Recommended shelf and in the ledger below.';
			recommendSkill = '';
			if (role === 'teacher') await loadTeacherData(); else await loadParent();
		});
	}

	// ----- classrooms / invites / people -----
	async function loadSchoolYears(admin = false) {
		try {
			const r = await api(admin ? '/api/admin/school-years' : '/api/teacher/school-years');
			schoolYears = r.school_years ?? [];
			if (!newClassroomYear && schoolYears.length) {
				newClassroomYear = schoolYears[0].id;
			}
		} catch { schoolYears = []; }
	}
	async function loadClassrooms() {
		try {
			await loadSchoolYears();
			const r = await api('/api/teacher/classrooms');
			classrooms = r.classrooms ?? [];
			try {
				const ms = await api('/api/teacher/schools');
				mySchools = ms.schools ?? [];
				if (!newClassroomSchool && mySchools.length)
					newClassroomSchool = (mySchools.find((x: any) => x.is_primary) ?? mySchools[0]).id;
			} catch { mySchools = []; }
			classroomsError = '';
		} catch (e: any) { classrooms = []; classroomsError = e.message; }
	}
	async function saveSchoolYear() {
		await guard(async () => {
			const body = { label: yearForm.label.trim(),
				starts_on: yearForm.starts_on, ends_on: yearForm.ends_on };
			let id = yearForm.id;
			if (id) await put(`/api/admin/school-years/${id}`, body);
			else id = (await post('/api/admin/school-years', body)).id ?? 0;
			yearForm = { id: 0, label: '', starts_on: '', ends_on: '' };
			await loadSchoolYears(true);
			notice = 'School year saved.';
			goAdmin('school-years', id ? `/${id}` : '');
		});
	}
	async function deleteSchoolYear(id: number) {
		await guard(async () => {
			await api(`/api/admin/school-years/${id}`, { method: 'DELETE' });
			await loadSchoolYears(true);
			notice = 'School year deleted.';
			goAdmin('school-years');
		});
	}
	async function setClassroomStatus(status: string) {
		await guard(async () => {
			await post(`/api/teacher/classrooms/${classroom.id}/status`, { status });
			await refreshClassroom();
			notice = status === 'closed'
				? 'Classroom closed (complete). History and student ledgers stay; reopen to make changes.'
				: 'Classroom reopened.';
		});
	}
	async function loadInvites() {
		try {
			const r = await api('/api/people/invites');
			invites = r.invites ?? [];
			invitesError = '';
		} catch (e: any) { invites = []; invitesError = e.message; }
	}
	async function loadKnownParents() {
		try {
			const r = await api('/api/people/parents');
			knownParents = r.parents ?? [];
			parentsError = '';
		} catch (e: any) { knownParents = []; parentsError = e.message; }
	}
	async function fetchClassroom(id: number) {
		classroom = await api(`/api/teacher/classrooms/${id}`);
		classroomForm = {
			name: classroom.name ?? '',
			description: classroom.description ?? '',
			google_classroom_url: classroom.google_classroom_url ?? '',
			floor: classroom.floor ?? '',
			room_number: classroom.room_number ?? '',
			school_year_id: classroom.school_year_id ?? 0,
			school_id: classroom.school_id ?? 0
		};
		if (!classroom.students?.some((s: any) => s.id === rosterStudentId)) {
			rosterStudentId = 0;
		}
	}
	// Teacher level navigation is hash-driven; these helpers
	// only set the hash and the hashchange listener (or
	// loadTeacher on first entry) syncs state from it.
	function goTeacher(hash: string) {
		if (location.hash === hash) syncTeacherFromHash();
		else location.hash = hash;
	}
	const classroomHash = () => `#teacher/classroom/${classroom.id}`;
	const studentHash = (sid: number) => `${classroomHash()}/student/${sid}`;
	async function syncTeacherFromHash() {
		const parts = location.hash.replace(/^#/, '').split('/').filter(Boolean);
		// parts: teacher [new-classroom | classroom {id}
		//   [edit | add-student | student {sid} [edit [parent]]]]
		if (parts[0] !== 'teacher' || parts.length === 1) {
			teacherLevel = 'list'; classroom = null; rosterStudentId = 0;
			return;
		}
		if (parts[1] === 'new-classroom') {
			teacherLevel = 'new-classroom'; classroom = null; rosterStudentId = 0;
			return;
		}
		if (parts[1] !== 'classroom' || !Number(parts[2])) {
			teacherLevel = 'list'; classroom = null;
			return;
		}
		const cid = Number(parts[2]);
		await guard(async () => {
			if (classroom?.id !== cid) {
				await fetchClassroom(cid);
				await loadKnownParents();
				await loadUnlinked('teacher');
			}
			if (parts[3] === 'add-student') {
				teacherLevel = 'add-student';
				teacherTab = parts[4] === 'parent' ? 'parent' : 'student';
				rosterStudentId = 0;
			} else if (parts[3] === 'student' && Number(parts[4])) {
				const sid = Number(parts[4]);
				const st = classroom.students?.find((x: any) => x.id === sid);
				if (!st) throw new Error('That student is not in this classroom.');
				rosterStudentId = sid;
				selectedChild = sid;
				editStudentForm = { display_name: st.display_name, avatar: st.avatar || '🦊' };
				if (parts[5] === 'edit') {
					teacherLevel = 'edit-student';
					teacherTab = parts[6] === 'parent' ? 'parent' : 'student';
				} else {
					teacherLevel = 'student';
				}
			} else if (parts[3] === 'edit') {
				teacherLevel = 'edit-classroom';
				rosterStudentId = 0;
			} else {
				teacherLevel = 'classroom';
				rosterStudentId = 0;
			}
		});
		if (error) { teacherLevel = classroom ? 'classroom' : 'list'; }
	}
	async function refreshClassroom() {
		await loadClassrooms();
		if (classroom) await fetchClassroom(classroom.id);
	}
	async function createClassroom() {
		await guard(async () => {
			if (!newClassroomName.trim()) throw new Error('Give the classroom a name first.');
			const r = await post('/api/teacher/classrooms', { name: newClassroomName.trim(), school_year_id: newClassroomYear, school_id: newClassroomSchool });
			newClassroomName = '';
			await loadClassrooms();
			notice = 'Classroom created.';
			if (r.id) goTeacher(`#teacher/classroom/${r.id}`);
		});
	}
	async function saveClassroom() {
		await guard(async () => {
			if (!classroomForm.name.trim()) throw new Error('Give the classroom a name first.');
			await put(`/api/teacher/classrooms/${classroom.id}`, {
				name: classroomForm.name.trim(),
				description: classroomForm.description.trim(),
				google_classroom_url: classroomForm.google_classroom_url.trim(),
				floor: classroomForm.floor.trim(),
				room_number: classroomForm.room_number.trim(),
				school_year_id: classroomForm.school_year_id,
				school_id: classroomForm.school_id
			});
			await refreshClassroom();
			notice = 'Classroom saved.';
			goTeacher(classroomHash());
		});
	}
	async function deleteClassroom() {
		if (!confirm(`Delete classroom “${classroom.name}”? Students and their work stay; only the classroom grouping goes.`)) return;
		await guard(async () => {
			await api(`/api/teacher/classrooms/${classroom.id}`, { method: 'DELETE' });
			classroom = null;
			await loadClassrooms();
			notice = 'Classroom deleted.';
			goTeacher('#teacher');
		});
	}
	async function removeFromClassroom(studentId: number) {
		await guard(async () => {
			await api(`/api/teacher/classrooms/${classroom.id}/students/${studentId}`,
				{ method: 'DELETE' });
			await refreshClassroom();
			notice = 'Removed from the classroom (their account and work stay).';
		});
	}
	async function addExistingToClassroom() {
		await guard(async () => {
			if (!rosterAddId) throw new Error('Pick a roster student first.');
			await post(`/api/teacher/classrooms/${classroom.id}/students`,
				{ student_id: Number(rosterAddId) });
			rosterAddId = 0;
			await refreshClassroom();
			notice = 'Student added to the classroom.';
		});
	}
	// Create an invite and surface its link exactly once. The
	// caller sets the final notice after its own reloads.
	async function createInvite(payload: any) {
		const r = await post('/api/people/invite', payload);
		lastInvite = r.invite;
		inviteCopied = false;
		await loadInvites();
		await tick();
		document.getElementById('invite-link')
			?.scrollIntoView({ behavior: 'smooth', block: 'center' });
		return r.invite;
	}
	const inviteLink = $derived(lastInvite?.invite_url
		? new URL(lastInvite.invite_url, location.origin).href : '');
	async function copyInviteLink() {
		try {
			await navigator.clipboard.writeText(inviteLink);
			inviteCopied = true;
		} catch {
			// Clipboard can be unavailable (plain http on the LAN):
			// select the text so a manual copy is one keystroke.
			const el = document.getElementById('invite-link-url') as HTMLInputElement | null;
			el?.select();
		}
	}
	async function revokeInvite(id: number) {
		await guard(async () => {
			await post(`/api/people/invites/${id}/revoke`, {});
			if (lastInvite?.id === id) lastInvite = null;
			await loadInvites();
			notice = 'Invite revoked.';
		});
	}
	// Paths into a classroom: pick a Janus student already
	// waiting (link profile + PIN), create a local profile, or
	// invite by username / email (enrolment rides the invite).
	// Every path lands on the student's Parent tab next, so
	// adding the parent is the obvious following step.
	async function addStudentToClassroom() {
		await guard(async () => {
			const f = classStudentForm;
			if (!f.display_name.trim()) throw new Error('Display name is required.');
			if (!f.pin) throw new Error('Set a PIN (4+ digits) so they can log in on a shared device.');
			let sid = 0;
			let msg = '';
			if (classStudentPath === 'unlinked' || classStudentPath === 'create') {
				if (classStudentPath === 'unlinked' && !f.janus_sub)
					throw new Error('Pick a Janus student waiting to be linked.');
				const r = await post('/api/teacher/students', {
					display_name: f.display_name.trim(),
					avatar: f.avatar.trim() || '🦊',
					pin: f.pin,
					janus_sub: classStudentPath === 'unlinked' ? f.janus_sub : ''
				});
				sid = r.id;
				await post(`/api/teacher/classrooms/${classroom.id}/students`,
					{ student_id: sid });
				msg = classStudentPath === 'unlinked'
					? 'Student linked and added to the classroom. Now add their parents.'
					: r.linked === false && auth.me?.mode === 'janus'
						? 'Student created and added to the classroom. Their PIN starts working once you link a Janus account (Edit → Student). Now add their parents.'
						: 'Student created and added to the classroom. Now add their parents.';
			} else {
				if (classStudentPath === 'username' && !f.username.trim())
					throw new Error('Username is required for a username invite.');
				if (classStudentPath === 'email' && !f.email.trim())
					throw new Error('Email is required for an email invite.');
				const inv = await createInvite({
					role: 'student',
					username: classStudentPath === 'username' ? f.username.trim() : undefined,
					email: classStudentPath === 'email' ? f.email.trim() : undefined,
					display_name: f.display_name.trim(),
					avatar: f.avatar.trim() || '🦊',
					classroom_id: classroom.id,
					pin: f.pin
				});
				sid = inv.student_id;
				msg = 'Invite created — copy the link below and send it yourself. Basecamp sends no email. Now add their parents.';
			}
			classStudentForm = { display_name: '', avatar: '🦊', username: '', email: '', pin: '', janus_sub: '' };
			await loadTeacherData();
			await fetchClassroom(classroom.id);
			notice = msg;
			if (sid) goTeacher(`${studentHash(sid)}/edit/parent`);
		});
	}
	async function linkStudentJanus() {
		await guard(async () => {
			if (!linkStudentSub.trim())
				throw new Error('Pick a waiting Janus student or paste their Janus account id.');
			await post('/api/people/link-student',
				{ student_id: rosterStudentId, janus_sub: linkStudentSub.trim() });
			linkStudentSub = '';
			await loadTeacherData();
			await fetchClassroom(classroom.id);
			notice = 'Janus account linked — their PIN can log in once the student role is granted in Janus.';
		});
	}
	async function saveStudentProfile() {
		await guard(async () => {
			if (!editStudentForm.display_name.trim())
				throw new Error('Display name is required.');
			await put(`/api/teacher/students/${rosterStudentId}`, {
				display_name: editStudentForm.display_name.trim(),
				avatar: editStudentForm.avatar.trim() || '🦊'
			});
			await loadTeacherData();
			await fetchClassroom(classroom.id);
			const st = classroom.students?.find((x: any) => x.id === rosterStudentId);
			if (st) editStudentForm = { display_name: st.display_name, avatar: st.avatar || '🦊' };
			notice = 'Student saved.';
		});
	}
	// Three paths to a parent for the selected roster student:
	// link a known parent now, or invite by username / email.
	// Either way the form resets to its default mode and the
	// success state offers 'Add another parent', because a
	// student commonly has more than one.
	function resetParentForm() {
		parentPath = 'known';
		parentForm = { sub: '', username: '', email: '', display_name: '' };
	}
	async function addAnotherParent() {
		resetParentForm();
		parentAdded = ''; parentAddedFor = 0;
		await tick();
		const el = document.getElementById('add-parent-heading');
		el?.scrollIntoView({ behavior: 'smooth', block: 'center' });
		el?.focus({ preventScroll: true });
	}
	async function addParentToStudent() {
		await guard(async () => {
			if (!rosterStudentId) throw new Error('Open a student first.');
			const f = parentForm;
			const studentName = rosterStudent?.display_name ?? 'this student';
			if (parentPath === 'known') {
				if (!f.sub) throw new Error('Pick a known parent first.');
				const picked = knownParents.find((p: any) => p.sub === f.sub);
				await post('/api/people/link-parent',
					{ student_id: rosterStudentId, parent_sub: f.sub });
				resetParentForm();
				await refreshClassroom();
				parentAddedFor = rosterStudentId;
				parentAdded = `${picked?.display_name || picked?.username || 'Parent'} linked — they can now see ${studentName}.`;
				notice = 'Parent linked.';
			} else {
				if (parentPath === 'username' && !f.username.trim())
					throw new Error('Username is required for a username invite.');
				if (parentPath === 'email' && !f.email.trim())
					throw new Error('Email is required for an email invite.');
				const who = f.display_name.trim()
					|| (parentPath === 'username' ? f.username.trim() : f.email.trim());
				await createInvite({
					role: 'parent',
					username: parentPath === 'username' ? f.username.trim() : undefined,
					email: parentPath === 'email' ? f.email.trim() : undefined,
					display_name: f.display_name.trim() || undefined,
					student_id: rosterStudentId
				});
				resetParentForm();
				await refreshClassroom();
				parentAddedFor = rosterStudentId;
				parentAdded = `Invite created for ${who} — copy the link in the Invites panel below and send it yourself. Claiming links them to ${studentName}.`;
				parentLevel = 'home';
			notice = 'Invite created — copy the link below and send it yourself. Basecamp sends no email.';
			}
		});
	}
	async function unlinkParent(studentId: number, parentSub: string) {
		await guard(async () => {
			await post('/api/people/unlink-parent',
				{ student_id: studentId, parent_sub: parentSub });
			await refreshClassroom();
			notice = 'Parent unlinked.';
		});
	}
	// Parent add-child, invite paths (beside create/pick): the
	// claim links the student to this parent.
	async function inviteChild() {
		await guard(async () => {
			const f = parentInviteForm;
			if (!newStudent.display_name.trim()) throw new Error('Display name is required.');
			if (!newStudent.pin) throw new Error('Set a PIN (4+ digits) so they can log in on a shared device.');
			if (parentChildPath === 'username' && !f.username.trim())
				throw new Error('Username is required for a username invite.');
			if (parentChildPath === 'email' && !f.email.trim())
				throw new Error('Email is required for an email invite.');
			await createInvite({
				role: 'student',
				username: parentChildPath === 'username' ? f.username.trim() : undefined,
				email: parentChildPath === 'email' ? f.email.trim() : undefined,
				display_name: newStudent.display_name.trim(),
				avatar: newStudent.avatar.trim() || '🦊',
				pin: newStudent.pin
			});
			parentInviteForm = { username: '', email: '' };
			newStudent = { display_name: '', avatar: '🦊', pin: '', janus_sub: '' };
			notice = 'Invite created — copy the link below and send it yourself. Basecamp sends no email.';
		});
	}
	function fmtDay(v: any): string {
		if (v == null || v === '' || v === 0) return '—';
		const d = new Date(v < 1e12 ? v * 1000 : v);
		return isNaN(d.getTime()) ? '—' : d.toLocaleDateString();
	}
	function fmtDuration(ms: any): string {
		if (ms == null) return '—';
		const sec = Math.round(ms / 1000);
		return sec < 60 ? `${sec}s` : `${Math.floor(sec / 60)}m ${sec % 60}s`;
	}
	function sourceLabel(src: string): string {
		return ({ teacher: '🍎 Teacher', parent: '👨‍👩‍👧 Parent', self: '🧒 Self',
			plan: '🏕️ Plan', assigned: '📌 Assigned', unknown: '—' } as any)[src] ?? src;
	}
	function fmtWhen(v: any): string {
		if (v == null || v === '') return '—';
		const d = typeof v === 'number'
			? new Date(v < 1e12 ? v * 1000 : v) : new Date(v);
		return isNaN(d.getTime()) ? String(v) : d.toLocaleString();
	}
	const rosterStudent = $derived(
		classroom?.students?.find((s: any) => s.id === rosterStudentId) ?? null);
	const addableRosterStudents = $derived((teacherData?.students ?? [])
		.filter((c: any) => !classroom?.students?.some((s: any) => s.id === c.id)));

	// ----- teacher / content / admin -----
	async function loadTeacherData() {
		teacherData = await api('/api/teacher/roster');
		await loadUnlinked('teacher');
		await loadClassrooms();
		await loadInvites();
	}
	async function loadTeacher() {
		await guard(async () => {
			await loadTeacherData();
			view = 'teacher';
			// Land on the level the hash names (deep link /
			// back button); plain entry is the classroom list.
			if (location.hash.startsWith('#teacher')) await syncTeacherFromHash();
			else { teacherLevel = 'list'; classroom = null; }
		});
	}
	async function loadContent() {
		await guard(async () => {
			const [sk, w, t, sub, cur] = await Promise.all([
				api('/api/content/skills'), api('/api/content/words'),
				api('/api/content/templates'), api('/api/content/subjects'),
				api('/api/content/curriculum')]);
			contentSkills = sk.skills;
			contentWords = w.words;
			contentTemplates = t.templates;
			subjectRecords = sub.subjects;
			curriculumEntries = cur.entries;
			view = 'content';
			syncContentFromHash();
		});
	}
	function contentHash(tab: string, rest = '') {
		return `#content/${tab}${rest}`;
	}
	function goContent(tab: string, rest = '') {
		history.pushState(null, '', contentHash(tab, rest));
		syncContentFromHash();
	}
	function syncContentFromHash() {
		const parts = location.hash.replace(/^#content\/?/, '').split('/').filter(Boolean);
		const tab = (['skills', 'subjects', 'curriculum', 'words', 'templates'].includes(parts[0])
			? parts[0] : 'skills') as typeof contentTab;
		contentTab = tab;
		previewItems = []; previewFor = '';
		if (tab === 'skills') {
			if (parts[1] === 'new') { contentLevel = 'skill-new'; startSkillForm(null); }
			else if (parts[1]) {
				detailSkillSlug = decodeURIComponent(parts[1]);
				if (parts[2] === 'edit') {
					contentLevel = 'skill-edit';
					const sk = contentSkills.find((x: any) => x.slug === detailSkillSlug);
					if (sk) startSkillForm(sk);
				} else {
					contentLevel = 'skill';
					loadPreview('skill', detailSkillSlug);
				}
			} else contentLevel = 'list';
		} else if (tab === 'subjects') {
			if (parts[1] === 'new') {
				contentLevel = 'subject-new';
				subjectForm = { slug: '', name: '', icon: '', description: '',
					sort: subjectRecords.length + 1, strandsText: '' };
			} else if (parts[1]) {
				detailSubjectSlug = decodeURIComponent(parts[1]);
				if (parts[2] === 'edit') {
					contentLevel = 'subject-edit';
					const sub = subjectRecords.find((x: any) => x.slug === detailSubjectSlug);
					if (sub) subjectForm = { ...sub, strandsText: sub.strands.join('\n') };
				} else contentLevel = 'subject';
			} else contentLevel = 'list';
		} else if (tab === 'curriculum') {
			if (parts[1] === 'new') {
				contentLevel = 'curriculum-new';
				curriculumForm = { id: 0, jurisdiction, subject: 'mathematics',
					grade_min: 1, grade_max: 8, strand: '', code: '', title: '',
					bullets: '', source_url: '', source_verified: false, skills: [] };
			} else if (parts[1]) {
				detailCurriculumId = Number(parts[1]) || 0;
				if (parts[2] === 'edit') {
					contentLevel = 'curriculum-edit';
					const e = curriculumEntries.find((x: any) => x.id === detailCurriculumId);
					if (e) curriculumForm = { ...e };
				} else contentLevel = 'curriculum';
			} else contentLevel = 'list';
		} else if (tab === 'words') {
			if (parts[1] === 'new') {
				contentLevel = 'word-new';
				newWord = { word: '', level: 1, kind: 'sight', hint: '' };
			} else if (parts[1]) {
				detailWord = decodeURIComponent(parts[1]);
				if (parts[2] === 'edit') {
					contentLevel = 'word-edit';
					const w = contentWords.find((x: any) => x.word === detailWord);
					if (w) newWord = { ...w };
				} else contentLevel = 'word';
			} else contentLevel = 'list';
		} else {
			if (parts[1]) {
				detailTemplateId = decodeURIComponent(parts[1]);
				contentLevel = 'template';
				loadPreview('template', detailTemplateId);
			} else contentLevel = 'list';
		}
	}
	async function loadPreview(kind: 'skill' | 'template', id: string) {
		try {
			const r = await post(`/api/content/${kind}s/${encodeURIComponent(id)}/preview`,
				{ count: kind === 'skill' ? 10 : 5 });
			previewItems = r.items ?? [];
			previewFor = `${kind}:${id}`;
		} catch (e: any) { error = e.message; }
	}
	function sortSkills(key: string) {
		if (skillSortKey === key) skillSortDir = (skillSortDir * -1) as 1 | -1;
		else { skillSortKey = key; skillSortDir = 1; }
		skillViewMode = 'flat';
	}
	function toggleFold(slug: string) {
		const next = new Set(collapsedSkills);
		if (next.has(slug)) next.delete(slug); else next.add(slug);
		collapsedSkills = next;
	}
	// Form state from a skill (edit) or a template (new). Param
	// fields render from the template schema; int-list edits as
	// comma text and parses back on save.
	function startSkillForm(skill: any) {
		if (skill) {
			skillForm = { slug: skill.slug, name: skill.name, subject: skill.subject,
				strand: skill.strand, grade: skill.grade, expectation: skill.expectation,
				template_id: skill.template_id, params: { ...skill.params },
				prereqs: [...skill.prereqs] };
		} else {
			const t = contentTemplates[0];
			skillForm = { slug: '', name: '', subject: t?.subject_hint ?? 'mathematics',
				strand: '', grade: 1, expectation: '', template_id: t?.id ?? '',
				params: {}, prereqs: [] };
			applyTemplateDefaults();
		}
	}
	function applyTemplateDefaults() {
		if (!skillForm || !formTemplate) return;
		const params: any = {};
		for (const f of formTemplate.fields) {
			params[f.key] = skillForm.params[f.key] ?? structuredClone(f.default);
		}
		skillForm.params = params;
		if (!skillForm.slug) skillForm.subject = formTemplate.subject_hint;
	}
	function paramText(key: string): string {
		const v = skillForm?.params?.[key];
		return Array.isArray(v) ? v.join(', ') : String(v ?? '');
	}
	function setParam(field: any, raw: string) {
		if (!skillForm) return;
		if (field.kind === 'int-list') {
			skillForm.params[field.key] = raw.split(',')
				.map((x) => parseInt(x.trim(), 10)).filter((n) => !Number.isNaN(n));
		} else if (field.kind === 'int') {
			skillForm.params[field.key] = parseInt(raw, 10) || 0;
		} else skillForm.params[field.key] = raw;
	}
	async function saveSkill() {
		await guard(async () => {
			if (!formTemplate) throw new Error('Pick a template first.');
			const params = { ...skillForm.params };
			if (formTemplate.op) params.op = formTemplate.op;
			const body = { slug: skillForm.slug, name: skillForm.name.trim(),
				subject: skillForm.subject, strand: skillForm.strand.trim(),
				grade: Number(skillForm.grade), expectation: skillForm.expectation.trim(),
				template: formTemplate.activity, params, prereqs: skillForm.prereqs };
			let slug = skillForm.slug;
			if (slug) await put(`/api/content/skills/${slug}`, body);
			else slug = (await post('/api/content/skills', body)).slug;
			notice = `Skill saved (template ${formTemplate.id} v${formTemplate.version}).`;
			await loadContent();
			goContent('skills', `/${slug}`);
		});
	}
	async function saveWord() {
		await guard(async () => {
			await post('/api/content/words', { ...newWord, level: Number(newWord.level) });
			notice = 'Word saved to the user layer.';
			const word = newWord.word.trim().toLowerCase();
			await loadContent();
			goContent('words', `/${encodeURIComponent(word)}`);
		});
	}
	async function saveSubject() {
		await guard(async () => {
			const body = { slug: subjectForm.slug, name: subjectForm.name.trim(),
				icon: subjectForm.icon.trim(), description: subjectForm.description.trim(),
				sort: Number(subjectForm.sort) || 0,
				strands: subjectForm.strandsText.split('\n').map((x: string) => x.trim()).filter(Boolean) };
			let slug = subjectForm.slug;
			if (slug) await put(`/api/content/subjects/${slug}`, body);
			else slug = (await post('/api/content/subjects', body)).slug;
			notice = 'Subject saved.';
			await loadContent();
			goContent('subjects', `/${slug}`);
		});
	}
	async function saveCurriculum() {
		await guard(async () => {
			const body = { ...curriculumForm,
				grade_min: Number(curriculumForm.grade_min),
				grade_max: Number(curriculumForm.grade_max) };
			let id = curriculumForm.id;
			if (id) await put(`/api/content/curriculum/${id}`, body);
			else id = (await post('/api/content/curriculum', body)).id;
			notice = 'Curriculum entry saved.';
			await loadContent();
			goContent('curriculum', `/${id}`);
		});
	}
	// ----- taxonomy admin: boards, schools, holidays -----
	async function loadTaxonomy() {
		try {
			const [b, sc, people] = await Promise.all([
				api('/api/admin/boards'), api('/api/admin/schools'),
				api('/api/admin/taxonomy-people')]);
			boards = b.boards ?? []; schools = sc.schools ?? [];
			taxonomyPeople = people;
			const adminBoards = boards.filter((x: any) => x.can_admin);
			const adminSchools = schools.filter((x: any) => x.can_admin);
			if (!adminBoards.some((x: any) => x.id === schoolForm.board_id))
				schoolForm.board_id = adminBoards[0]?.id ?? 0;
			if (!adminSchools.some((x: any) => x.id === hireForm.school_id))
				hireForm.school_id = adminSchools[0]?.id ?? 0;
			if (!adminSchools.some((x: any) => x.id === scopeForm.school_id))
				scopeForm.school_id = adminSchools[0]?.id ?? 0;
			if (!adminBoards.some((x: any) => x.id === scopeForm.board_id))
				scopeForm.board_id = adminBoards[0]?.id ?? 0;
		} catch (e: any) { error = e.message; }
	}
	async function loadCalendar() {
		try { calendar = await api('/api/calendar'); } catch { calendar = null; }
		if (calendar?.current_year && !closureYearId) {
			closureYearId = calendar.current_year.id;
			closureForm.school_year_id = closureYearId;
		}
	}
	async function loadClosures() {
		if (!closureYearId) await loadCalendar();
		try {
			const r = await api(`/api/admin/closures?school_year_id=${closureYearId}`);
			closures = r.closures ?? [];
		} catch { closures = calendar?.closures ?? []; }
	}
	async function saveBoard() {
		await guard(async () => {
			if (!boardForm.name.trim()) throw new Error('Give the board a name first.');
			const body = { name: boardForm.name.trim(), slug: boardForm.slug.trim(),
				description: boardForm.description.trim(), city: boardForm.city.trim(),
				address: boardForm.address.trim(), phone: boardForm.phone.trim(),
				email: boardForm.email.trim(), website: boardForm.website.trim() };
			let id = boardForm.id;
			if (id) await put(`/api/admin/boards/${id}`, body);
			else id = (await post('/api/admin/boards', body)).id ?? 0;
			boardForm = blankBoard();
			await loadTaxonomy(); notice = 'School board saved.';
			goAdmin('boards', id ? `/${id}` : '');
		});
	}
	async function deleteBoard(id: number) {
		await guard(async () => {
			await api(`/api/admin/boards/${id}`, { method: 'DELETE' });
			await loadTaxonomy(); notice = 'School board deleted.';
			goAdmin('boards');
		});
	}
	async function saveSchool() {
		await guard(async () => {
			const body = { board_id: Number(schoolForm.board_id), name: schoolForm.name.trim(),
				slug: schoolForm.slug.trim(), description: schoolForm.description.trim(),
				city: schoolForm.city.trim(), address: schoolForm.address.trim(),
				phone: schoolForm.phone.trim(), email: schoolForm.email.trim(),
				website: schoolForm.website.trim() };
			if (!body.name) throw new Error('Give the school a name first.');
			let id = schoolForm.id;
			if (id) await put(`/api/admin/schools/${id}`, body);
			else id = (await post('/api/admin/schools', body)).id ?? 0;
			schoolForm = blankSchool(body.board_id);
			await loadTaxonomy(); notice = 'School saved.';
			goAdmin('schools', id ? `/${id}` : '');
		});
	}
	async function deleteSchool(id: number) {
		await guard(async () => {
			await api(`/api/admin/schools/${id}`, { method: 'DELETE' });
			await loadTaxonomy(); notice = 'School deleted.';
			goAdmin('schools');
		});
	}
	// School admin hiring: known user joins now; username/email
	// get a teacher invite whose claim joins the named school.
	// The Janus teacher grant remains a Janus admin step.
	async function hireTeacher() {
		await guard(async () => {
			const schoolId = Number(hireForm.school_id);
			if (!schoolId) throw new Error('Pick the school this teacher joins.');
			if (hirePath === 'known') {
				if (!hireForm.sub) throw new Error('Pick a known user first.');
				await post('/api/admin/teacher-schools', {
					teacher_sub: hireForm.sub, username: '',
					school_id: schoolId, is_primary: hireForm.is_primary });
				notice = 'Teacher added to the school. They need the teacher role in Janus to use it.';
			} else {
				if (hirePath === 'username' && !hireForm.username.trim())
					throw new Error('Username is required for a username invite.');
				if (hirePath === 'email' && !hireForm.email.trim())
					throw new Error('Email is required for an email invite.');
				await createInvite({
					role: 'teacher', school_id: schoolId,
					username: hirePath === 'username' ? hireForm.username.trim() : undefined,
					email: hirePath === 'email' ? hireForm.email.trim() : undefined,
					display_name: hireForm.display_name.trim() || undefined });
				notice = 'Teacher invite created — copy the link below and send it yourself. Claiming joins them to the school; a Janus admin must still grant the teacher role.';
			}
			hireForm = { ...hireForm, sub: '', username: '', email: '',
				display_name: '', is_primary: false };
			await loadTaxonomy();
			goAdmin('schools', `/${schoolId}`);
		});
	}
	async function removeMembership(teacherSub: string, schoolId: number) {
		await guard(async () => {
			await post('/api/admin/teacher-schools/remove',
				{ teacher_sub: teacherSub, school_id: schoolId });
			await loadTaxonomy(); notice = 'Teacher removed from school.';
		});
	}
	async function addScope() {
		await guard(async () => {
			await post('/api/admin/admin-scopes', {
				role: scopeForm.role, sub: scopeForm.sub, username: scopeForm.username.trim(),
				board_id: Number(scopeForm.board_id), school_id: Number(scopeForm.school_id) });
			const role = scopeForm.role;
			const boardId = Number(scopeForm.board_id);
			const schoolId = Number(scopeForm.school_id);
			scopeForm = { ...scopeForm, sub: '', username: '' };
			await loadTaxonomy();
			if (role === 'board_admin' && boardId) goAdmin('boards', `/${boardId}`);
			else if (schoolId) goAdmin('schools', `/${schoolId}`);
			notice = 'Admin scope assigned. The Janus role grant itself is still a Janus admin step.';
		});
	}
	async function removeScope(role: string, sub: string, boardId = 0, schoolId = 0) {
		await guard(async () => {
			await post('/api/admin/admin-scopes/remove',
				{ role, sub, board_id: boardId, school_id: schoolId });
			await loadTaxonomy(); notice = 'Admin scope removed.';
		});
	}
	function resetClosureForm() {
		const adminBoards = boards.filter((b: any) => b.can_admin);
		const adminSchools = schools.filter((x: any) => x.can_admin);
		closureForm = { id: 0, school_year_id: closureYearId,
			board_id: adminSurface === 'board' ? (selectedBoardId || adminBoards[0]?.id || 0)
				: adminSurface === 'school' ? (adminSchools[0]?.board_id ?? 0) : 0,
			school_id: adminSurface === 'school' ? (adminSchools[0]?.id ?? 0) : 0,
			name: '', kind: 'pa', starts_on: '', ends_on: '' };
	}
	async function saveClosure() {
		await guard(async () => {
			const body = { school_year_id: Number(closureForm.school_year_id || closureYearId),
				board_id: Number(closureForm.board_id), school_id: Number(closureForm.school_id),
				name: closureForm.name.trim(), kind: closureForm.kind,
				starts_on: closureForm.starts_on, ends_on: closureForm.ends_on || closureForm.starts_on };
			let id = closureForm.id;
			if (id) await put(`/api/admin/closures/${id}`, body);
			else id = (await post('/api/admin/closures', body)).id ?? 0;
			resetClosureForm();
			await loadClosures(); await loadCalendar();
			notice = 'Closure saved — days-left updated.';
			goAdmin('holidays', id ? `/${id}` : '');
		});
	}
	async function deleteClosure(id: number) {
		await guard(async () => {
			await api(`/api/admin/closures/${id}`, { method: 'DELETE' });
			await loadClosures(); await loadCalendar(); notice = 'Closure deleted.';
			goAdmin('holidays');
		});
	}
	function personName(sub: string): string {
		if (sub.startsWith('pending-username:')) return `${sub.slice(17)} (pending first login)`;
		const p = taxonomyPeople.people?.find((x: any) => x.sub === sub);
		return p ? (p.display_name || p.username || sub) : sub;
	}
	function schoolName(id: number): string {
		return schools.find((s: any) => s.id === id)?.name ?? `#${id}`;
	}
	function boardName(id: number): string {
		return boards.find((b: any) => b.id === id)?.name ?? `#${id}`;
	}
	// Assign picker: default grade range centred on the child's
	// frontier grade ±1 (adults only — nominal grade is never in
	// student payloads). UI filter only, never a hard rule:
	// 'show all levels' keeps backfill one click away.
	function frontierGrade(c: any): number {
		const rows = c?.analytics?.skills ?? [];
		const active = rows.filter((r: any) =>
			['practising', 'introduced', 'shaky'].includes(r.state));
		const pool = active.length ? active
			: rows.filter((r: any) => r.state === 'unseen');
		if (pool.length) return Math.min(...pool.map((r: any) => r.skill.grade ?? 1));
		const solid = rows.filter((r: any) => r.state === 'solid');
		return solid.length ? Math.max(...solid.map((r: any) => r.skill.grade ?? 1)) : 4;
	}
	function assignableSkills(c: any): any[] {
		if (c && assignForChild !== c.id) {
			assignForChild = c.id;
			const centre = frontierGrade(c);
			assignMinGrade = Math.max(1, centre - 1);
			assignMaxGrade = centre + 1;
			assignShowAll = false;
		}
		return (c?.analytics?.skills ?? []).filter((r: any) =>
			(assignSubject === 'all' || r.skill.subject === assignSubject)
			&& (assignShowAll || ((r.skill.grade ?? 1) >= assignMinGrade
				&& (r.skill.grade ?? 1) <= assignMaxGrade)));
	}
	// Admin level navigation. The hash is the address
	// (#board-admin/schools/3/edit); goAdmin applies the level
	// in-page and pushState's the hash, so back button fires
	// hashchange -> loadAdmin -> syncAdminFromHash.
	function adminPrefix(): string {
		return adminSurface === 'board' ? 'board-admin'
			: adminSurface === 'school' ? 'school-admin' : 'settings';
	}
	function adminHash(tab: string, suffix = ''): string {
		return `#${adminPrefix()}/${tab}${suffix}`;
	}
	function applyAdminRoute(tab: string, rest: string[]) {
		settingsTab = tab;
		adminLevel = 'list';
		const id = Number(rest[0]);
		if (rest[0] === 'new') {
			adminLevel = tab === 'boards' ? 'board-new'
				: tab === 'schools' ? 'school-new'
				: tab === 'holidays' ? 'closure-new'
				: tab === 'school-years' ? 'year-new' : 'list';
			if (adminLevel === 'board-new') boardForm = blankBoard();
			if (adminLevel === 'school-new' && !schoolForm.name)
				schoolForm = blankSchool(selectedBoardId
					|| boards.find((b: any) => b.can_admin)?.id || 0);
			if (adminLevel === 'closure-new') resetClosureForm();
			if (adminLevel === 'year-new')
				yearForm = { id: 0, label: '', starts_on: '', ends_on: '' };
		} else if (id) {
			if (tab === 'boards') {
				detailBoardId = id;
				adminLevel = rest[1] === 'edit' ? 'board-edit'
					: rest[1] === 'scope' ? 'scope' : 'board';
				if (adminLevel === 'board-edit' && detailBoard)
					boardForm = { ...detailBoard };
				if (adminLevel === 'scope')
					scopeForm = { ...scopeForm, role: 'board_admin', board_id: id };
			} else if (tab === 'schools') {
				detailSchoolId = id;
				adminLevel = rest[1] === 'edit' ? 'school-edit'
					: rest[1] === 'hire' ? 'hire'
					: rest[1] === 'scope' ? 'scope' : 'school';
				if (adminLevel === 'school-edit' && detailSchool)
					schoolForm = { ...detailSchool };
				if (adminLevel === 'hire') hireForm = { ...hireForm, school_id: id };
				if (adminLevel === 'scope')
					scopeForm = { ...scopeForm, role: 'school_admin', school_id: id };
			} else if (tab === 'holidays') {
				detailClosureId = id;
				adminLevel = rest[1] === 'edit' ? 'closure-edit' : 'closure';
				if (adminLevel === 'closure-edit' && detailClosure)
					closureForm = { ...detailClosure, school_year_id: closureYearId };
			} else if (tab === 'school-years') {
				detailYearId = id;
				adminLevel = rest[1] === 'edit' ? 'year-edit' : 'year';
				if (adminLevel === 'year-edit' && detailYear)
					yearForm = { ...detailYear };
			} else if (tab === 'profiles') {
				detailProfileId = id;
				adminLevel = 'profile';
			}
		}
	}
	function goAdmin(tab: string, suffix = '') {
		const rest = suffix.replace(/^\//, '').split('/').filter(Boolean);
		applyAdminRoute(tab, rest);
		history.pushState(null, '', adminHash(tab, suffix));
		if (tab === 'database') refreshBackendStatus();
		if (tab === 'holidays' && adminLevel === 'list') loadClosures();
	}
	function syncAdminFromHash() {
		const parts = location.hash.replace(/^#/, '').split('/').filter(Boolean);
		// parts: prefix tab [id|new [edit|hire|scope]]
		if (parts[1]) applyAdminRoute(parts[1], parts.slice(2));
	}
	async function loadAdmin(surface: 'settings' | 'board' | 'school', tab: string) {
		adminSurface = surface;
		settingsTab = tab;
		if (surface === 'board' && scopeForm.role === 'board_admin'
			&& !hasRole('site_admin')) scopeForm.role = 'school_admin';
		await guard(async () => {
			// Profiles/database/school-years are site-admin only;
			// board/school surfaces load only scoped taxonomy.
			adminData = hasRole('site_admin')
				? await api('/api/admin/profiles')
				: { mode: auth.me?.mode, roles: auth.me?.user?.roles ?? [], profiles: [] };
			await loadSchoolYears(true);
			await loadTaxonomy();
			await loadCalendar();
			await loadClosures();
			await loadClassrooms();
			await loadInvites();
			if (!closureForm.id) resetClosureForm();
			view = 'settings';
			const prefix = adminPrefix();
			if (location.hash.startsWith(`#${prefix}/`)) syncAdminFromHash();
			else {
				adminLevel = 'list';
				history.replaceState(null, '', `#${prefix}/${tab}`);
			}
			if (settingsTab === 'database') await refreshBackendStatus();
		});
	}
	async function openSettingsTab(tab: string) {
		goAdmin(tab);
	}
	function newSchoolForBoard(boardId: number) {
		selectedBoardId = boardId;
		schoolForm = blankSchool(boardId);
		goAdmin('schools', '/new');
	}
	async function openAdminClassroom(id: number) {
		location.hash = `teacher/classroom/${id}`;
		await loadTeacher();
	}
	async function refreshBackendStatus() {
		try {
			backendStatus = await api('/api/settings/backend');
		} catch {
			backendStatus = null;
		}
	}
	async function backendTestConnect() {
		backendError = '';
		backendTestResult = null;
		backendResult = null;
		backendBusy = 'test';
		try {
			backendTestResult = await post('/api/settings/backend/test', {
				target: { ...backendForm, port: Number(backendForm.port) }
			});
		} catch (e: any) {
			backendError = e.message;
		} finally {
			backendBusy = '';
		}
	}
	async function backendRunMigrate() {
		backendError = '';
		backendTestResult = null;
		backendResult = null;
		backendReveal = false;
		backendCopied = false;
		backendBusy = 'migrate';
		try {
			backendResult = await post('/api/settings/backend/migrate', {
				target: { ...backendForm, port: Number(backendForm.port) },
				wipe: backendWipe,
				confirm: backendConfirm
			});
			// Target credentials have done their job; don't keep
			// them sitting in the form.
			backendForm.password = '';
			backendConfirm = '';
			await refreshBackendStatus();
		} catch (e: any) {
			backendError = e.message;
		} finally {
			backendBusy = '';
		}
	}
	async function backendCopyEnv() {
		if (!backendResult) return;
		await navigator.clipboard.writeText(backendResult.env_assignment);
		backendCopied = true;
	}

	const child = $derived(
		parentData?.children?.find((c: any) => c.id === selectedChild) ||
		teacherData?.students?.find((c: any) => c.id === selectedChild)
	);
</script>

{#snippet daysLeft(cal: any)}
	{#if cal?.current_year}
		<span class="chip" title="Weekdays minus closures, counting today if it is a school day">
			📅 {cal.days_left} school days left in {cal.current_year.label}
			(of {cal.total_school_days})</span>
	{/if}
{/snippet}

{#snippet assignPicker(c: any, role: 'parent' | 'teacher')}
	<div class="row">
		<label>Subject
			<select bind:value={assignSubject}>
				<option value="all">All</option>
				{#each [...new Set(c.analytics.skills.map((r: any) => r.skill.subject))] as sub}
					<option value={sub}>{sub}</option>
				{/each}
			</select>
		</label>
		<label>Levels
			<select bind:value={assignMinGrade} disabled={assignShowAll}>
				{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}<option value={g}>{g}</option>{/each}
			</select> –
			<select bind:value={assignMaxGrade} disabled={assignShowAll}>
				{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}<option value={g}>{g}</option>{/each}
			</select>
		</label>
		<label><input type="checkbox" bind:checked={assignShowAll} />
			Show all levels (backfill)</label>
	</div>
	<div class="row">
		<select bind:value={recommendSkill}>
			<option value="">Pick a skill…</option>
			{#each assignableSkills(c) as row}
				<option value={row.skill.slug}>
					{row.skill.name} (level {row.skill.grade} · {row.state})</option>
			{/each}
		</select>
		<button class={role === 'teacher' ? 'primary' : ''}
			onclick={() => recommend(role)}>{role === 'teacher' ? 'Assign' : 'Recommend'}</button>
	</div>
	<p class="muted small">Default range centres on their frontier level ±1.
		It is a filter, not a rule — foundations backfill stays available.</p>
{/snippet}

{#snippet arenaChart(runs: any[], adult: boolean)}
	<!-- Trail Check growth: level on the curriculum number line
	     over time, confidence band as whiskers. Student view is
	     growth-framed; adult view names the grade estimate. -->
	{#if runs?.length}
		{#each arenaSeries(runs) as series}
			{@const pts = arenaPoints(series.runs)}
			<p><strong>{adult ? series.subject : '🧭 Your trail'}</strong>
				{#if adult}<span class="muted">latest level
					{pts[pts.length - 1].level.toFixed(1)}
					(band {pts[pts.length - 1].band_low.toFixed(1)}–{pts[pts.length - 1].band_high.toFixed(1)})</span>{/if}</p>
			<svg viewBox="0 0 600 190" style="width:100%;max-width:640px" role="img"
				aria-label="Trail Check growth chart for {series.subject}">
				{#each [1, 4, 7, 10, 12] as g}
					<line x1="40" x2="560" y1={170 - (g / 12.5) * 150} y2={170 - (g / 12.5) * 150}
						stroke="currentColor" opacity="0.15" />
					{#if adult}<text x="8" y={174 - (g / 12.5) * 150} fill="currentColor" opacity="0.6" font-size="11">{g}</text>{/if}
				{/each}
				{#if pts.length > 1}
					<polyline fill="none" stroke="#f2a541" stroke-width="3"
						points={pts.map((pt: any) => `${pt.x},${pt.y}`).join(' ')} />
				{/if}
				{#each pts as pt}
					<line x1={pt.x} x2={pt.x} y1={pt.yHi} y2={pt.yLo} stroke="#f2a541" opacity="0.5" stroke-width="3" />
					<circle cx={pt.x} cy={pt.y} r="6" fill="#f2a541" />
					<text x={pt.x} y="188" fill="currentColor" opacity="0.6" font-size="10" text-anchor="middle">
						{new Date(pt.finished_at * 1000).toLocaleDateString()}</text>
				{/each}
			</svg>
		{/each}
	{/if}
{/snippet}


{#snippet hikeLog(hist: any)}
	<!-- Completed hikes: log, gentle streak (one rest day
	     forgiven), best streak, 14-day trail-minutes chart,
	     streak milestones. Same view student + parent/teacher. -->
	{#if hist?.total_hikes}
		<p>
			<span class="chip solid">🥾 {hist.streak}-day hike streak</span>
			<span class="chip">best {hist.best_streak}</span>
			<span class="chip">{hist.total_hikes} hikes · {Math.round(hist.total_trail_minutes)} trail minutes</span>
			<span class="chip">🎯 {hist.goals_reached} goals reached</span>
			{#each hist.milestones ?? [] as m}
				<span class="chip solid">🏅 {m.label} +{m.capers} 🪙</span>
			{/each}
		</p>
		<svg viewBox="0 0 560 110" style="width:100%;max-width:560px" role="img"
			aria-label="Trail minutes per day, last 14 days">
			{#each hist.daily ?? [] as d, i}
				{@const max = Math.max(30, ...(hist.daily ?? []).map((x: any) => x.minutes))}
				<rect x={10 + i * 39} y={95 - (d.minutes / max) * 80} width="28"
					height={Math.max(2, (d.minutes / max) * 80)} rx="4"
					fill="#f2a541" opacity={d.minutes ? 1 : 0.25} />
				{#if d.minutes}<text x={24 + i * 39} y={90 - (d.minutes / max) * 80}
					fill="currentColor" font-size="10" text-anchor="middle">{Math.round(d.minutes)}</text>{/if}
			{/each}
			<text x="10" y="108" fill="currentColor" opacity="0.6" font-size="10">trail minutes · last 14 days</text>
		</svg>
		<div class="table-scroll"><table>
			<thead><tr><th>Date</th><th>Trail minutes</th><th>Questions</th>
				<th>Skills touched</th><th>Jars completed</th><th>Goal</th></tr></thead>
			<tbody>
				{#each hist.hikes as h}
					<tr>
						<td>{new Date(h.date * 1000).toLocaleDateString()}</td>
						<td>{Math.round(h.weighted_minutes)} / {h.goal_minutes}</td>
						<td>{h.correct}/{h.answered} correct</td>
						<td>{h.touched.map((t: any) => t.name).join(', ') || '—'}</td>
						<td>{h.completed_jars.map((t: any) => '🫙 ' + t.name).join(', ') || '—'}</td>
						<td>{h.goal_reached ? '🎯 reached' : '🏕️ ended early'}</td>
					</tr>
				{/each}
			</tbody>
		</table></div>
	{/if}
{/snippet}

{#snippet reportCard(c: any)}
	<!-- Bank-ledger report card: one chronological table of
	     assigned (pending or attempted) and self/plan sets.
	     The ledger belongs to the student, across classrooms
	     and years; assigning classroom is context snapshot. -->
	<div class="panel">
		<h2>📒 Ledger</h2>
		<p class="muted">{c.analytics.solid_count} skills solid ·
			{c.analytics.sets_completed} sets ·
			{c.analytics.streak}-day streak
			{#each Object.entries(c.analytics.best_wpm ?? {}) as [skill, wpm]}
				<span class="chip">⌨️ {skill}: best {Math.round(wpm as number)} WPM</span>
			{/each}</p>
		{#if c.analytics.ledger?.length}
			<div class="table-scroll"><table>
				<thead><tr><th>Source</th><th>Skill</th><th>Assigned by</th>
					<th>Assigned</th><th>Attempted</th><th>Time</th>
					<th>Score</th><th>Status</th></tr></thead>
				<tbody>
					{#each c.analytics.ledger as row}
						<tr>
							<td>{sourceLabel(row.source)}</td>
							<td>{row.skill_name}</td>
							<td>{row.assigned_by ?? '—'}
								{#if row.classroom_name}<br /><span class="muted">{row.classroom_name}{#if row.school_name} · {row.school_name}{/if}{#if row.board_name} · {row.board_name}{/if}{#if row.school_year_label} · {row.school_year_label}{/if}</span>{/if}</td>
							<td>{fmtDay(row.assigned_at)}</td>
							<td>{fmtDay(row.attempted_at)}</td>
							<td>{fmtDuration(row.duration_ms)}</td>
							<td>{row.score == null ? '—'
								: `${row.correct}/${row.items} (${Math.round(row.score * 100)}%)`}
								{#if row.typing_wpm}<br /><span class="muted">⌨️ {Math.round(row.typing_wpm)} WPM · {Math.round((row.typing_accuracy ?? 0) * 100)}% acc</span>{/if}</td>
							<td><span class="chip {row.status === 'pending' ? 'shaky' : 'solid'}">{row.status}</span></td>
						</tr>
					{/each}
				</tbody>
			</table></div>
		{:else}
			<p class="muted">Nothing yet — assigned sets appear here
				before they are attempted; self-picked sets land here too.</p>
		{/if}
	</div>
	{#if c.analytics.hikes?.total_hikes}
	<div class="panel">
		<h2>🥾 Hike log</h2>
		<p class="muted">Completed backpack hikes. Streak forgives one rest day.</p>
		{@render hikeLog(c.analytics.hikes)}
	</div>
	{/if}
	{#if c.analytics.arena_runs?.length}
	<div class="panel">
		<h2>🧭 Trail Check growth</h2>
		<p class="muted">Adaptive diagnostic level (grade estimate) over time.
			No coins, mastery untouched — assessment only.</p>
		{@render arenaChart(c.analytics.arena_runs, true)}
	</div>
	{/if}
	<div class="panel">
		<h2>Coverage</h2>
		<div class="row">
			{#each c.analytics.coverage_summary ?? [] as cs}
				<span class="chip">{cs.subject}: {cs.solid}/{cs.total} solid
					· {cs.practising} practising · {cs.shaky} shaky · {cs.unseen} unseen</span>
			{/each}
		</div>
		<div class="row">
			<label>Subject
				<select bind:value={coverageSubject}>
					<option value="all">All</option>
					{#each [...new Set(c.analytics.skills.map((r: any) => r.skill.subject))] as sub}
						<option value={sub}>{sub}</option>
					{/each}
				</select>
			</label>
			<label><input type="checkbox" bind:checked={showUnseen} /> Show unseen skills</label>
		</div>
		<table>
			<thead><tr><th>Skill</th><th>Grade</th><th>State</th><th>First-try</th></tr></thead>
			<tbody>
				{#each c.analytics.skills.filter((r: any) =>
					(coverageSubject === 'all' || r.skill.subject === coverageSubject) &&
					(showUnseen || r.state !== 'unseen')) as row}
					<tr><td>{row.skill.name}</td><td>{row.skill.grade}</td>
						<td><span class="chip {row.state}">{row.state}</span></td>
						<td>{row.first_try_accuracy == null ? '—'
							: Math.round(row.first_try_accuracy * 100) + '%'}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
{/snippet}

{#if error}<p class="error panel" id="page-error" role="alert">{error}</p>{/if}
{#if notice}<p class="good panel">{notice}</p>{/if}
{#each incomingChats.filter((r: any) => !chatRoom && r.state === 'ringing' && !r.i_initiated && !r.i_supervise) as r}
	<p class="good panel">📞 {r.other?.avatar} {r.other?.name} wants a campfire chat!
		<button class="primary" onclick={() => openChat(r)}>Answer</button></p>
{/each}

{#if pendingInvite}
	<div class="panel invite-banner">
		<h2>✉️ You have a Basecamp invite</h2>
		{#if !auth.me?.user}
			<p>Log in and the invite will be claimed automatically —
				it is held in this tab while you sign in.</p>
			{#if auth.me?.mode === 'janus'}
				<a class="btn primary big" href="/auth/login">Log in with Janus</a>
			{:else}
				<p class="muted">Standalone demo: use a demo parent/teacher
					login below and the invite claims itself.</p>
			{/if}
		{:else if auth.me.user.auth_method === 'pin'}
			<p class="muted">Invites are claimed by a parent/teacher account,
				not a student PIN login. Log out and sign in with Janus,
				then open the invite link again.</p>
		{:else}
			{#if claimError}<p class="error">Claiming failed: {claimError}</p>{/if}
			<p class="row">
				<button class="primary" onclick={async () => {
					await tryClaimInvite();
					const claimNotice = notice;
					await route();
					if (claimNotice) notice = claimNotice;
				}}>Claim invite</button>
				<button onclick={dismissInvite}>Dismiss</button>
			</p>
		{/if}
		{#if auth.me?.user?.auth_method === 'pin'}<p><button onclick={dismissInvite}>Dismiss invite</button></p>{/if}
	</div>
{/if}

{#snippet invitesPanel()}
	<div class="panel">
		<h2>✉️ Invites</h2>
		<p class="muted">Basecamp sends no email — copy each invite link
			yourself and send it however you like. Claiming links the
			person here, but a Janus admin must still grant their role
			(student / parent / teacher) in Janus.</p>
		{#if lastInvite}
			<div class="invite-link" id="invite-link">
				<p><strong>Invite link for {lastInvite.display_name || lastInvite.email || lastInvite.username || lastInvite.role}</strong>
					— shown once, copy it now:</p>
				<div class="row">
					<input id="invite-link-url" readonly value={inviteLink}
						onclick={(e) => e.currentTarget.select()} />
					<button class="primary" onclick={copyInviteLink}>
						{inviteCopied ? 'Copied ✓' : 'Copy link'}</button>
					<button onclick={() => (lastInvite = null)}>Done</button>
				</div>
			</div>
		{/if}
		{#if invitesError}
			<p class="muted">Invites are not available right now ({invitesError}).</p>
		{:else if invites.length === 0}
			<p class="muted">No invites yet.</p>
		{:else}
			<table>
				<thead><tr><th>Role</th><th>Email / username</th><th>Status</th>
					<th>Expires</th><th></th></tr></thead>
				<tbody>
					{#each invites as inv}
						<tr>
							<td>{inv.role}</td>
							<td>{inv.email || inv.username || inv.display_name || '—'}{#if inv.display_name && (inv.email || inv.username)} <span class="muted">({inv.display_name})</span>{/if}</td>
							<td><span class="chip">{inv.status}</span></td>
							<td>{fmtWhen(inv.expires_at)}</td>
							<td>{#if !['claimed', 'revoked', 'expired'].includes(inv.status)}
								<button onclick={() => revokeInvite(inv.id)}>Revoke</button>{/if}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{/if}
	</div>
{/snippet}



{#snippet fakeEmail(it: any)}
	{@const e = typingFigure(it)}
	<div class="fake-email" aria-label="Pretend email">
		<div class="fake-email-head">
			<span>📥 Fake inbox</span><span class="muted small">pretend mail — nothing here is real or clickable</span>
		</div>
		<p class="fake-email-from"><strong>{e.from_name}</strong>
			<span class="muted">&lt;{e.from_addr}&gt;</span></p>
		<p class="fake-email-subject">{e.subject}</p>
		<p class="fake-email-body">{e.body}</p>
		{#if e.link_text}
			<p><span class="fake-link" title="Pretend link — in a real inbox, hover to see where it really goes">{e.link_text}</span>
				<span class="muted small">→ really goes to <code>{e.link_url}</code></span></p>
		{/if}
		{#if e.attachment}<p class="muted">📎 Attachment: {e.attachment}</p>{/if}
	</div>
{/snippet}

{#snippet figureSvg(figure: string)}
	{#if figure}
		{@const f = JSON.parse(figure)}
		<svg class="figure" viewBox="0 0 300 270" role="img"
			aria-label={f.shape === 'dice' ? `Dice showing ${f.values.join(' and ')}` : 'Geometry figure'}>
			{#if f.shape === 'dice'}
				{@const n = f.values.length}
				{@const size = n === 1 ? 150 : n === 2 ? 128 : 92}
				{@const gap = 14}
				{@const x0 = (300 - (n * size + (n - 1) * gap)) / 2}
				{@const y0 = (270 - size) / 2}
				{#each f.values as v, i}
					{@const x = x0 + i * (size + gap)}
					<rect x={x} y={y0} width={size} height={size} rx={size * 0.16} class="die" />
					{#each DICE_PIPS[v] ?? [] as [px, py]}
						<circle cx={x + size * (0.24 + px * 0.26)} cy={y0 + size * (0.2 + py * 0.2)}
							r={size * 0.085} class="pip" />
					{/each}
				{/each}
			{:else if f.shape === 'gate'}
				<line x1="20" y1="95" x2="90" y2="95" class="fig-line" />
				{#if f.gate !== 'NOT'}<line x1="20" y1="175" x2="90" y2="175" class="fig-line" />{/if}
				{#if f.gate === 'AND' || f.gate === 'NAND'}
					<path d="M90,55 L165,55 A80,80 0 0 1 165,215 L90,215 Z" class="fig-shape" />
				{:else if f.gate === 'NOT'}
					<polygon points="90,65 210,135 90,205" class="fig-shape" />
				{:else}
					<path d="M90,55 Q140,135 90,215 Q190,215 235,135 Q190,55 90,55 Z" class="fig-shape" />
					{#if f.gate === 'XOR'}<path d="M70,55 Q120,135 70,215" fill="none" class="fig-line" />{/if}
				{/if}
				{#if f.gate === 'NAND' || f.gate === 'NOR' || f.gate === 'NOT'}
					<circle cx={f.gate === 'NOT' ? 222 : 248} cy="135" r="12" class="fig-shape" />
				{/if}
				<line x1={f.gate === 'NOT' ? 234 : 260} y1="135" x2="292" y2="135" class="fig-line" />
			{:else if f.shape === 'axes-point' || f.shape === 'axes-line'}
				{#each Array(11) as _, i}
					<line x1={25 + i * 25} y1="10" x2={25 + i * 25} y2="260" class="grid-line" />
					<line x1="25" y1={10 + i * 25} x2="275" y2={10 + i * 25} class="grid-line" />
				{/each}
				<line x1="150" y1="10" x2="150" y2="260" class="fig-line" />
				<line x1="25" y1="135" x2="275" y2="135" class="fig-line" />
				{#if f.shape === 'gate'}
				<line x1="20" y1="95" x2="90" y2="95" class="fig-line" />
				{#if f.gate !== 'NOT'}<line x1="20" y1="175" x2="90" y2="175" class="fig-line" />{/if}
				{#if f.gate === 'AND' || f.gate === 'NAND'}
					<path d="M90,55 L165,55 A80,80 0 0 1 165,215 L90,215 Z" class="fig-shape" />
				{:else if f.gate === 'NOT'}
					<polygon points="90,65 210,135 90,205" class="fig-shape" />
				{:else}
					<path d="M90,55 Q140,135 90,215 Q190,215 235,135 Q190,55 90,55 Z" class="fig-shape" />
					{#if f.gate === 'XOR'}<path d="M70,55 Q120,135 70,215" fill="none" class="fig-line" />{/if}
				{/if}
				{#if f.gate === 'NAND' || f.gate === 'NOR' || f.gate === 'NOT'}
					<circle cx={f.gate === 'NOT' ? 222 : 248} cy="135" r="12" class="fig-shape" />
				{/if}
				<line x1={f.gate === 'NOT' ? 234 : 260} y1="135" x2="292" y2="135" class="fig-line" />
			{:else if f.shape === 'axes-point'}
					<circle cx={150 + f.x * 25} cy={135 - f.y * 25} r="8" class="map-pin-dot" />
				{:else}
					<line x1="25" y1={135 - (f.m * -5 + f.b) * 25} x2="275"
						y2={135 - (f.m * 5 + f.b) * 25} class="fig-line" />
				{/if}
			{:else if f.shape === 'unit-circle'}
				{@const rad = (f.degrees * Math.PI) / 180}
				<circle cx="150" cy="135" r="105" class="fig-shape" />
				<line x1="30" y1="135" x2="270" y2="135" class="grid-line" />
				<line x1="150" y1="15" x2="150" y2="255" class="grid-line" />
				<line x1="150" y1="135" x2={150 + 105 * Math.cos(rad)} y2={135 - 105 * Math.sin(rad)} class="fig-line" />
				<circle cx={150 + 105 * Math.cos(rad)} cy={135 - 105 * Math.sin(rad)} r="8" class="map-pin-dot" />
				<text x="150" y="265" text-anchor="middle" class="fig-label">{f.degrees}°</text>
			{:else if f.shape === 'wave'}
				<line x1="20" y1="135" x2="285" y2="135" class="fig-line" />
				<polyline class="fig-line" fill="none" points={Array.from({length: 61}, (_, i) => {
					const deg = i * 12; const y = 135 - f.amplitude * 24 * Math.sin((deg / f.period) * 2 * Math.PI);
					return `${20 + i * 4.4},${y}`; }).join(' ')} />
			{:else if f.shape === 'triangle'}
				<polygon points={f.points} class="fig-shape" />
			{:else if f.shape === 'circle'}
				<circle cx="150" cy="135" r="95" class="fig-shape" />
			{:else if f.shape === 'angle'}
				{@const rad = (f.degrees * Math.PI) / 180}
				<line x1="60" y1="220" x2="270" y2="220" class="fig-line" />
				<line x1="60" y1="220" x2={60 + 210 * Math.cos(rad)} y2={220 - 210 * Math.sin(rad)} class="fig-line" />
				<circle cx="60" cy="220" r="7" class="map-pin-dot" />
			{:else}
				<polygon points={f.points} class="fig-shape" />
				{#if f.label_top}<text x="150" y="45" text-anchor="middle" class="fig-label">{f.label_top}</text>{/if}
				{#if f.label_side}<text x="18" y="140" text-anchor="middle" class="fig-label">{f.label_side}</text>{/if}
			{/if}
		</svg>
	{/if}
{/snippet}

{#snippet gridMap(interactive: boolean)}
	<svg class="canada-map" viewBox="0 0 1000 700" role="img" aria-label="Coordinate grid 0 to 10"
		onclick={interactive ? mapClick : undefined}>
		{#each Array(11) as _, i}
			<line x1={i * 100} y1="0" x2={i * 100} y2="700" class="grid-line" />
			<line x1="0" y1={i * 70} x2="1000" y2={i * 70} class="grid-line" />
			<text x={i * 100 + 6} y="692" class="fig-label">{i}</text>
			<text x="6" y={700 - i * 70 - 6} class="fig-label">{i}</text>
		{/each}
		{#if pinPos && interactive}
			<circle cx={pinPos.x} cy={pinPos.y} r="16" class="map-pin-dot" />
			<text x={pinPos.x} y={pinPos.y - 24} text-anchor="middle" font-size="34">📍</text>
		{/if}
	</svg>
{/snippet}

{#snippet canadaMap(regions: [string, string][], interactive: boolean, grid = false, marker: any = null)}
	<svg class="canada-map" viewBox="0 0 1000 700" role="img"
		aria-label="Simplified map of Canada"
		onclick={interactive && (item?.kind === 'map-pin' || item?.kind === 'latlong-pin') ? mapClick : undefined}>
		{#each regions as [name, points], i}
			<!-- svelte-ignore a11y_no_static_element_interactions -->
			<polygon {points} class="map-region" tabindex={interactive ? 0 : -1}
				role="button" aria-label={name}
				onkeydown={(e) => { if (interactive && item?.kind !== 'map-pin' && item?.kind !== 'latlong-pin' && (e.key === 'Enter' || e.key === ' ')) regionTap(name); }}
				style={item?.kind === 'map-colour' && Object.values(matchPairs).includes(name)
					? `fill:${MAP_COLOURS[Object.keys(matchPairs).findIndex((k) => matchPairs[k] === name) % MAP_COLOURS.length]}`
					: item?.kind === 'map-label' && Object.values(matchPairs).includes(name)
						? 'fill:var(--accent)' : ''}
				onclick={interactive && item?.kind !== 'map-pin' && item?.kind !== 'latlong-pin'
					? () => regionTap(name) : undefined}>
				<title>{name}</title>
			</polygon>
		{/each}
		{#each MAP_LAKES as [name, points]}
			<polygon {points} class="map-lake" pointer-events="none"><title>Lake {name}</title></polygon>
		{/each}
		{#if grid}
			{#each MAP_GRID_LON as [label, x]}
				<line x1={x} y1="0" x2={x} y2="700" class="map-grid-line" pointer-events="none" />
				<text x={x + 4} y="694" class="map-grid-label" pointer-events="none">{label}</text>
			{/each}
			{#each MAP_GRID_LAT as [label, y]}
				<line x1="0" y1={y} x2="1000" y2={y} class="map-grid-line" pointer-events="none" />
				<text x="6" y={y - 5} class="map-grid-label" pointer-events="none">{label}</text>
			{/each}
		{/if}
		{#if marker}
			<circle cx={marker.x} cy={marker.y} r="14" class="map-pin-dot" pointer-events="none" />
			<text x={marker.x} y={marker.y - 22} text-anchor="middle" font-size="34" pointer-events="none">📍</text>
		{/if}
		{#if pinPos && interactive}
			<circle cx={pinPos.x} cy={pinPos.y} r="16" class="map-pin-dot" />
			<text x={pinPos.x} y={pinPos.y - 24} text-anchor="middle" font-size="34">📍</text>
		{/if}
	</svg>
{/snippet}

{#snippet previewPanel(kind: 'skill' | 'template', id: string)}
	<div class="preview">
		<div class="row" style="justify-content:space-between;align-items:center">
			<h3>Preview a set</h3>
			<div class="row">
				<label><input type="checkbox" bind:checked={previewShowAnswers} />
					Show answers</label>
				<button onclick={() => loadPreview(kind, id)}>↻ Regenerate</button>
			</div>
		</div>
		<p class="muted small">Generated by the same engine students get; nothing is recorded.</p>
		{#if previewFor === `${kind}:${id}`}
			<ol class="preview-list">
				{#each previewItems as it}
					<li>
						<p class="prompt" class:mono={it.prompt.includes('─')}>{it.prompt}</p>
						{@render figureSvg(it.figure ?? '')}
						{#if it.kind === 'grid-pin'}{@render gridMap(false)}{/if}
						{#if it.kind === 'choice'}
							<div class="choices">
								{#each it.choices as c}<button class="big" disabled>{c}</button>{/each}
							</div>
						{:else if it.kind === 'entry-number' || it.kind === 'entry-word'}
							<input class="entry" disabled placeholder={it.kind === 'entry-number' ? 'type a number' : 'type the word'} />
						{:else if it.kind === 'number-line'}
							<input class="line" type="range" min={it.line_min} max={it.line_max}
								step={it.line_step} disabled />
							<div class="row" style="justify-content:space-between">
								<span>{it.line_min}</span><span>{it.line_max}</span></div>
						{:else if it.kind === 'map-pin' || it.kind === 'map-label' || it.kind === 'map-colour' || it.kind === 'latlong-pin' || it.kind === 'latlong-read'}
							{@render canadaMap(it.kind === 'map-colour' ? LANDFORM_REGIONS : MAP_REGIONS, false, it.kind.startsWith('latlong'), it.kind === 'latlong-read' ? typingFigure(it) : null)}
							{#if it.left?.length}<p class="muted">Labels: {it.left.join(' · ')}</p>{/if}
						{:else if it.kind === 'match'}
							<div class="match">
								<div>{#each it.left as l}<button class="big" disabled>{l}</button>{/each}</div>
								<div>{#each it.right as r}<button class="big" disabled>{r}</button>{/each}</div>
							</div>
						{:else if it.kind === 'email-safety' || it.kind === 'email-action'}
							{@render fakeEmail(it)}
							<div class="choices">
								{#each it.choices as c}<button class="big" disabled>{c}</button>{/each}
							</div>
						{:else if it.kind === 'email-reply'}
							{@render fakeEmail(it)}
							<textarea class="entry" disabled placeholder="Write your reply…"></textarea>
						{:else if it.kind === 'typing'}
							<p class="typing-target preview-typing">{typingFigure(it).target}</p>
							<p class="muted small">Hangman blanks in play; physical keyboard recommended.</p>
						{:else if it.kind === 'sort-columns'}
							<div class="sort-cols" style="grid-template-columns: repeat({it.right.length}, 1fr)">
								{#each it.right as col}<div class="sort-col"><h3>{col}</h3></div>{/each}
							</div>
							<p class="muted">Sort: {it.left.join(' · ')}</p>
						{/if}
						{#if previewShowAnswers}
							<p class="good">Answer: {it.answer}</p>
							<p class="muted small">{it.explanation}</p>
						{/if}
					</li>
				{/each}
			</ol>
		{:else}<p class="muted">Generating…</p>{/if}
	</div>
{/snippet}

{#snippet teacherCrumbs(crumbs: { label: string; href?: string }[])}
	<nav class="breadcrumbs" aria-label="Breadcrumb">
		{#each crumbs as c, i}
			{#if i > 0}<span class="crumb-sep" aria-hidden="true">/</span>{/if}
			{#if c.href}<a href={c.href}>{c.label}</a>
			{:else}<span aria-current="page">{c.label}</span>{/if}
		{/each}
	</nav>
{/snippet}

{#if switcherViews.length && view !== 'player' && view !== 'home' && view !== 'noaccess'}
	<nav class="row view-switcher" aria-label="Switch view">
		{#each switcherViews as v}
			<button class:active={view === v.id || (v.id === 'student' && view === 'store')
				|| (view === 'settings' && v.id === adminSurface)}
				onclick={() => switchView(v.id)}>{v.label}</button>
		{/each}
	</nav>
{/if}

{#if view === 'noaccess'}
	<div class="panel">
		<h1>Not granted yet</h1>
		<p>You are signed in, but you have not been granted access to
			Marsairforce's Basecamp yet. An administrator must grant your
			account a role (student, parent, teacher, content_admin,
			board_admin, school_admin or site_admin) in Janus.</p>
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
					{#each [1,2,3,4,5,6,7,8,9,10,11,12] as l}<option value={l}>Level {l}</option>{/each}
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

		<div class="panel login-panel" id="student-login" tabindex="-1">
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

		<div class="panel login-panel" id="adult-login" tabindex="-1">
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
					<button onclick={() => demoLogin('board_admin')}>Board admin</button>
					<button onclick={() => demoLogin('school_admin')}>School admin</button>
				</div>
			{/if}
		</div>
	</div>

{:else if view === 'player' && playing && item}
	<div class="panel player">
		<div class="row" style="justify-content:space-between">
			<strong>{playing.backpack ? '🎒 ' : ''}{playing.skill.name}</strong>
			<span class="muted">{playing.backpack
				? `🥾 ${Math.round(playing.weighted)} of ${playing.goalMinutes} trail minutes · jar ${playing.jar.answered}/${playing.jar.target}`
				: playing.arena ? `${(playing.asked ?? 0) + 1} of ${playing.total}` : `${idx + 1} of ${playing.items.length}`}</span>
			<button onclick={cancelSet}>{playing.backpack ? '🏕️ End hike' : '✕ Cancel'}</button>
		</div>
		<div class="progress"><div style="width:{playing.backpack ? Math.min(100, (playing.weighted / playing.goalMinutes) * 100) : playing.arena ? ((playing.asked ?? 0) / playing.total) * 100 : (idx / playing.items.length) * 100}%"></div></div>
		{#if playing.backpack}
			<div class="row">
				{#each playing.jars ?? [] as j}
					<span class="chip" class:solid={j.almost}>🫙 {j.name} {j.answered}/{j.target}{j.to_go ? ` · ${j.to_go} to go!` : ''}</span>
				{/each}
			</div>
			{#if jarNotice}<p class="coins">{jarNotice}</p>{/if}
			<p class="muted small">Trail minutes grow when you answer — sitting still earns nothing, so no clock-watching. End the hike any time; jars keep their progress.</p>
		{/if}

		<p class="prompt" class:mono={item.prompt.includes('─')}>{item.prompt}</p>
		{@render figureSvg(item.figure ?? '')}

		{#if item.kind === 'email-safety' || item.kind === 'email-action'}
			{@render fakeEmail(item)}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done}
						onclick={() => submit(c)}>{c === 'Real' ? '✅ Real' : c === 'Scam' ? '🎣 Scam' : c === 'Phishing' ? '🪝 Phishing' : c === 'Spam' ? '🗑️ Spam' : c}</button>
				{/each}
			</div>
		{:else if item.kind === 'email-reply'}
			{@render fakeEmail(item)}
			<div class="reply-box">
				<label for="email-reply">✉️ Your reply</label>
				<textarea id="email-reply" class="entry" rows="3" bind:value={entry}
					disabled={!!feedback?.done} placeholder="Write a short, clear reply…"></textarea>
				<button class="primary big" disabled={!!feedback?.done || !entry.trim()}
					onclick={() => submit(entry)}>Send reply</button>
			</div>
		{:else if item.kind === 'choice'}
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
		{:else if item.kind === 'sort-columns'}
			<p class="muted">Drag each one into its column, or tap it, then tap the column. Tap a placed one to take it back.</p>
			<div class="choices">
				{#each item.left.filter((l: string) => !matchPairs[l]) as l}
					<button class="big" class:active={matchSel === l}
						draggable="true" ondragstart={() => (matchSel = l)}
						onclick={() => (matchSel = l)}>{l}</button>
				{/each}
			</div>
			<div class="sort-cols" style="grid-template-columns: repeat({item.right.length}, 1fr)">
				{#each item.right as col}
					<div class="sort-col" role="button" tabindex="0"
						ondragover={(e) => e.preventDefault()}
						ondrop={() => { if (matchSel) { matchPairs = { ...matchPairs, [matchSel]: col }; matchSel = null; } }}
						onclick={() => { if (matchSel) { matchPairs = { ...matchPairs, [matchSel]: col }; matchSel = null; } }}
						onkeydown={(e) => { if ((e.key === 'Enter' || e.key === ' ') && matchSel) { matchPairs = { ...matchPairs, [matchSel]: col }; matchSel = null; } }}>
						<h3>{col}</h3>
						{#each item.left.filter((l: string) => matchPairs[l] === col) as l}
							<button class="big" onclick={(e) => { e.stopPropagation(); const { [l]: _gone, ...rest } = matchPairs; matchPairs = rest; }}>{l}</button>
						{/each}
					</div>
				{/each}
			</div>
			<button class="primary big" disabled={!!feedback?.done}
				onclick={() => submit(JSON.stringify(matchPairs))}>Check my sorting</button>
		{:else if item.kind === 'typing'}
			{@const fig = typingFigure(item)}
			<p class="muted">⌨️ A physical keyboard works best here. Type each letter —
				correct fills <span class="type-good">green</span>, wrong flashes
				<span class="type-bad">red</span>{fig.advance === 'allow-errors' ? ' and moves on' : ' — type the right letter to advance'}.
				For a full typing course, try
				<a href="https://www.edclub.com/library/typing-jungle" target="_blank" rel="noopener">Typing Jungle</a>.</p>
			<div class="row">
				<label><input type="checkbox" bind:checked={showKeyboard} /> keyboard hint</label>
				<button onclick={toggleTypewriter} aria-pressed={typewriterSound}>
					{typewriterSound ? '🔊 Typewriter sound on' : '🔇 Typewriter sound off'}</button>
				{#if typeStart}<span class="chip">{typeErrors} wrong key{typeErrors === 1 ? '' : 's'}</span>{/if}
			</div>
			<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
			<div class="typing-target" tabindex="0" role="textbox" aria-label="Typing area — click and type"
				onkeydown={typingKeydown} onclick={(e) => (e.currentTarget as HTMLElement).focus()}>
				{#each (fig.target || '').split('') as ch, i}
					<span class="type-cell" class:space={ch === ' '}
						class:done={i < typePos && typeFilled[i] !== false}
						class:missed={i < typePos && typeFilled[i] === false}
						class:current={i === typePos}
						class:wrong={i === typeWrongAt}>
						<span class="type-char">{i < typePos || ch === ' ' ? (ch === ' ' ? '␣' : ch) : ch}</span>
						<span class="type-blank"></span>
					</span>
				{/each}
			</div>
			<p class="muted small">Click the letters, then type. The lit key is next.</p>
			{#if showKeyboard}
				<div class="type-keyboard" aria-hidden="true">
					{#each KEY_ROWS as row}
						<div class="type-krow">
							{#each row.split('') as k}
								<button class="type-key" class:next={(fig.target || '')[typePos]?.toLowerCase() === k}
									class:home={'asdfjkl;'.includes(k)}
									onclick={() => typeKey(k)}>{k}</button>
							{/each}
						</div>
					{/each}
					<div class="type-krow"><button class="type-key space-key"
						class:next={(fig.target || '')[typePos] === ' '}
						onclick={() => typeKey(' ')}>space</button></div>
				</div>
			{/if}
		{:else if item.kind === 'compass'}
			<svg class="figure" viewBox="0 0 300 270" role="img" aria-label="Compass rose">
				<circle cx="150" cy="135" r="105" class="fig-shape" />
				<polygon points="150,35 162,135 150,120 138,135" class="map-pin-dot" />
				<polygon points="150,235 162,135 138,135" class="fig-shape" />
				<polygon points="250,135 150,147 165,135 150,123" class="fig-shape" />
				<polygon points="50,135 150,147 150,123" class="fig-shape" />
				<text x="150" y="28" text-anchor="middle" class="fig-label">N</text>
				<text x="150" y="262" text-anchor="middle" class="fig-label">S</text>
				<text x="268" y="141" text-anchor="middle" class="fig-label">E</text>
				<text x="32" y="141" text-anchor="middle" class="fig-label">W</text>
				<text x="228" y="62" text-anchor="middle" class="fig-label">NE</text>
				<text x="228" y="222" text-anchor="middle" class="fig-label">SE</text>
				<text x="72" y="222" text-anchor="middle" class="fig-label">SW</text>
				<text x="72" y="62" text-anchor="middle" class="fig-label">NW</text>
			</svg>
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done} onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
		{:else if item.kind === 'latlong-read'}
			<p class="muted">Use the latitude (side) and longitude (bottom) grid lines. Canada is north and west.</p>
			{@render canadaMap(MAP_REGIONS, false, true, typingFigure(item))}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done} onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
		{:else if item.kind === 'latlong-pin'}
			<p class="muted">Find the latitude line, then the longitude line — pin where they cross. Or pick from the list.</p>
			{@render canadaMap(MAP_REGIONS, true, true)}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done} onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
			<button class="primary big" disabled={!pinPos || !!feedback?.done}
				onclick={() => pinPos && submit(`${pinPos.x},${pinPos.y}`)}>Place pin there 📍</button>
		{:else if item.kind === 'map-pin'}
			<p class="muted">Tap the map to drop your pin, or pick from the list (keyboard friendly).</p>
			{@render canadaMap(MAP_REGIONS, true)}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done}
						onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
			<button class="primary big" disabled={!pinPos || !!feedback?.done}
				onclick={() => pinPos && submit(`${pinPos.x},${pinPos.y}`)}>Place pin there 📍</button>
		{:else if item.kind === 'grid-pin'}
			<p class="muted">Tap the grid to drop your pin, or pick the coordinate from the list.</p>
			{@render gridMap(true)}
			<div class="choices">
				{#each item.choices as c}
					<button class="big" disabled={!!feedback?.done} onclick={() => submit(c)}>{c}</button>
				{/each}
			</div>
			<button class="primary big" disabled={!pinPos || !!feedback?.done}
				onclick={() => pinPos && submit(`${pinPos.x},${pinPos.y}`)}>Place pin there 📍</button>
		{:else if item.kind === 'map-label' || item.kind === 'map-colour'}
			<p class="muted">Tap a {item.kind === 'map-colour' ? 'landform name' : 'label'}, then tap its region on the map. Dragging works by tapping in order — big targets, no fiddly dragging.</p>
			<div class="choices">
				{#each item.left as l, i}
					<button class="big" class:active={matchSel === l}
						class:paired={!!matchPairs[l]}
						style={item.kind === 'map-colour' ? `border-color:${MAP_COLOURS[i % MAP_COLOURS.length]}` : ''}
						draggable="true" ondragstart={() => (matchSel = l)}
						onclick={() => (matchSel = l)}>
						{l}{#if matchPairs[l]} → {matchPairs[l]}{/if}
					</button>
				{/each}
			</div>
			{@render canadaMap(item.kind === 'map-colour' ? LANDFORM_REGIONS : MAP_REGIONS, true)}
			<button class="primary big" disabled={!!feedback?.done}
				onclick={() => submit(JSON.stringify(matchPairs))}>
				{item.kind === 'map-colour' ? 'Check my colours 🎨' : 'Check labels'}</button>
		{/if}

		{#if feedback}
			<div class="feedback" class:good={feedback.correct}>
				<p>{feedback.correct ? '✅ That’s it!' : '💡 Not quite — here’s the idea:'}</p>
				<p>{feedback.explanation}</p>
				{#if feedback.done}
					<button class="primary big" onclick={nextItem}>
						{playing.backpack ? 'Next on the trail ▶' : playing.arena ? (feedback.done && playing.next?.done ? 'See my trail 🧭' : 'Next ▶') : idx + 1 < playing.items.length ? 'Next ▶' : 'Finish 🏁'}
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
			{#if setResult.typing_wpm > 0}
				<p>⌨️ {Math.round(setResult.typing_wpm)} WPM · {Math.round(setResult.typing_accuracy * 100)}% accuracy</p>
			{/if}
			<button class="primary big" onclick={() => (view = 'home')}>Back to the menu</button>
		{:else}
			<h1>{setResult.new_badge ? '🏅 New trail marker!' : '🏁 Set complete'}</h1>
			<p>{setResult.correct} of {setResult.total} right on the first try.</p>
			{#if setResult.typing_wpm > 0}
				<p>⌨️ {Math.round(setResult.typing_wpm)} WPM · {Math.round(setResult.typing_accuracy * 100)}% accuracy
					{#if setResult.best_wpm > setResult.typing_wpm + 0.5}
						(best {Math.round(setResult.best_wpm)} WPM)
					{:else if setResult.best_wpm > 0}— new best! 🏆{/if}</p>
			{/if}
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

{:else if view === 'forum'}
	<Forum onclose={closeChat} />

{:else if view === 'chat' && chatRoom}
	<PracticeChat room={chatRoom} onclose={closeChat} />

{:else if view === 'backpack-result' && backpackResult}
	<div class="panel" style="text-align:center">
		<h1>{backpackResult.goal_reached ? '🥾 Trail goal reached!' : '🏕️ Back at basecamp'}</h1>
		<p>{Math.round(backpackResult.weighted_minutes)} of {backpackResult.goal_minutes}
			trail minutes · {backpackResult.answered} questions answered
			{#if backpackResult.correct != null}· {backpackResult.correct} correct{/if}.</p>
		{#each backpackResult.milestones ?? [] as m}
			<p class="coins">🎉🏅 {m.label}! Badge earned + {m.capers} capers 🪙</p>
		{/each}
		{#if backpackResult.history}
			<p><span class="chip solid">🥾 {backpackResult.history.streak}-day hike streak</span>
			<span class="chip">best {backpackResult.history.best_streak}</span></p>
		{/if}
		{#if backpackResult.completed_jar}
			<p class="coins">🫙 Jar complete: {backpackResult.completed_jar.name}
				{#if backpackResult.completed_jar.coins_earned}+{backpackResult.completed_jar.coins_earned} capers 🪙{/if}</p>
		{/if}
		{#if backpackResult.jars?.length}
			<h2>Your jars 🫙</h2>
			<div class="row" style="justify-content:center">
				{#each backpackResult.jars as j}
					<span class="chip" class:solid={j.almost}>{j.name} {j.answered}/{j.target} · {j.to_go} to go!</span>
				{/each}
			</div>
			<p class="muted">Jars keep their progress — finish one any time to earn its capers.</p>
		{/if}
		<p><button class="primary big" onclick={loadStudent}>Back to basecamp</button></p>
	</div>

{:else if view === 'arena-result' && arenaResult}
	<div class="panel" style="text-align:center">
		<h1>🧭 Trail Check complete</h1>
		<p>Great exploring! You answered {arenaResult.correct_count} of {arenaResult.items}.
			This was a check, not a test — no capers, nothing lost, and it helps
			Basecamp pick the right next steps for you.</p>
		{@render arenaChart(home?.arena_runs ?? [], false)}
		{#if arenaResult.frontier?.length}
			<h2>Good next steps on your trail</h2>
			<div class="row" style="justify-content:center">
				{#each arenaResult.frontier as f}
					<button class="primary big" onclick={() => startSet(f.slug, false)}>▶ {f.name}</button>
				{/each}
			</div>
		{/if}
		<p><button class="big" onclick={loadStudent}>Back to basecamp</button></p>
	</div>

{:else if view === 'student' && home}
	<div class="row" style="justify-content:space-between">
		<h1>🏕️ Today’s expedition</h1>
		<div class="row">
			<span class="chip">🪙 {home.balance} capers</span>
			<span class="chip">🔥 {home.streak}-day streak</span>
			{@render daysLeft(home.calendar)}
			<button onclick={() => (view = 'forum')}>🔥 Campfire boards</button>
			<button class="primary" onclick={loadStore}>🛒 Reward store</button>
		</div>
	</div>
	<p class="muted">
		Goal: {(home.goals.subjects ?? []).map((g: any) =>
			`${g.minutes} min ${g.label} (${Math.round(g.credit)} done)`).join(' + ')}
		{#if home.goals.plan_done_today}· ✅ plan complete today{/if}
	</p>
	<h2>Today’s plan</h2>
	<div class="grid">
		{#each home.plan as p}
			<div class="panel">
				<h3>{p.skill.name}</h3>
				<p class="muted">{p.why}</p>
				<button class="primary big" onclick={() => startSet(p.skill.slug, false, 'plan')}>▶ Start</button>
			</div>
		{/each}
	</div>
	{#if home.recommended.length}
		<h2>Recommended for you</h2>
		<div class="grid">
			{#each home.recommended as r}
				<div class="panel">
					<h3>{r.skill.name}</h3>
					<p class="muted">from {r.assigned_by}{#if r.classroom_name} · {r.classroom_name}{/if}{#if r.school_name} · {r.school_name}{/if}</p>
					{#if r.note}<p class="muted">{r.note}</p>{/if}
					<button class="primary big" onclick={() => startSet(r.skill.slug, false, r.source || 'assigned', r.id)}>▶ Start</button>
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
	{#if home.backpack?.enabled}
	<div class="panel">
		<h2>🎒 Backpack hiking</h2>
		<p class="muted">Pack some sets, enter the path, and work for a time
			goal. Questions mix from everything in your backpack. Each set
			is a jar of 10 — stop any time and the jar keeps its progress.</p>
		{#if home.backpack.jars?.length}
			<h3>Your jars 🫙</h3>
			<div class="row">
				{#each home.backpack.jars as j}
					<span class="chip" class:solid={j.almost}>
						{j.name} {j.answered}/{j.target}
						{#if j.almost}<strong>· {j.to_go} to go!</strong>
							<button class="primary" onclick={() => startBackpack([j.skill])}>Finish it ▶</button>
						{/if}
					</span>
				{/each}
			</div>
		{/if}
		<h3>Pack your backpack</h3>
		<p class="muted">🎒 Packed for you — open jars, assigned sets, and
			today’s plan start in the backpack. Tap a card to take it
			out or put it back in. {packSkills.length} packed.</p>
		<div class="pack-grid">
			{#each packOptions() as s}
				{@const jar = packJar(s.slug)}
				{@const reason = packReason(s.slug)}
				<button type="button" class="pack-card"
					class:packed={packSkills.includes(s.slug)}
					aria-pressed={packSkills.includes(s.slug)}
					aria-label="{s.name} — {packSkills.includes(s.slug) ? 'packed, tap to remove' : 'not packed, tap to add'}"
					onclick={() => togglePack(s.slug)}>
					<span class="pack-check" aria-hidden="true">{packSkills.includes(s.slug) ? '✓' : ''}</span>
					<span class="pack-name">{s.name}</span>
					<span class="pack-meta">{subjectLabel(s.subject)}</span>
					{#if jar}
						<span class="pack-jar">🫙 jar {jar.answered}/{jar.target}{#if jar.almost} · <strong>{jar.to_go} to go!</strong>{/if}</span>
						<span class="pack-jarbar"><span style="width:{Math.round((jar.answered / jar.target) * 100)}%"></span></span>
					{:else if reason}
						<span class="pack-jar">{reason}</span>
					{/if}
				</button>
			{/each}
		</div>
		{#if !packSkills.length}
			<p class="muted">Your backpack is empty — tap a card to pack a set.</p>
		{/if}
		<div class="row">
			<label>Hike for
				<select bind:value={packMinutes}>
					{#each [5, 10, 15, 20, 30, 45, 60].filter((m) => m <= home.backpack.goal_minutes) as m}
						<option value={m}>{m} trail minutes</option>
					{/each}
				</select>
			</label>
			<button class="primary big" disabled={!packSkills.length}
				onclick={() => startBackpack()}>🥾 Enter the path</button>
		</div>
		<p class="muted small">Trail minutes are weighted work, not clock time —
			answering moves you along, idling doesn't.</p>
		{#if home.backpack.history?.total_hikes}
			<h3>🥾 Your hike log</h3>
			{@render hikeLog(home.backpack.history)}
		{/if}
	</div>
	{/if}
	<div class="panel">
		<h2>🧭 Trail Check</h2>
		<p class="muted">A short exploring check — questions get easier or harder
			as you go, so Basecamp can find your trail. No capers, no losing:
			it just helps pick good next steps.</p>
		<div class="row">
			<label>Subject
				<select bind:value={arenaSubject}>
					{#each home.subjects ?? [] as sub}
						<option value={sub.slug}>{sub.icon} {sub.name}</option>
					{/each}
				</select>
			</label>
			<button class="primary big" onclick={startArena}>🧭 Start Trail Check</button>
		</div>
		{@render arenaChart(home.arena_runs ?? [], false)}
	</div>
	<h2>Pick anything</h2>
	<p class="muted">Showing skills on your trail first.
		<button onclick={() => (pickShowMore = !pickShowMore)}>
			{pickShowMore ? 'Show my trail only' : 'Show more (everything)'}</button></p>
	<div class="row">
		<label>Subject
			<select bind:value={pickSubject}>
				<option value="all">All subjects</option>
				{#each home.subjects ?? [] as sub}
					<option value={sub.slug}>{sub.icon} {sub.name}</option>
				{/each}
			</select>
		</label>
		<label>State
			<select bind:value={pickState}>
				<option value="all">All</option>
				<option value="unseen">Unseen</option>
				<option value="learning">Learning</option>
				<option value="solid">Solid</option>
			</select>
		</label>
		<label>Search <input bind:value={pickSearch} placeholder="skill name" /></label>
	</div>
	<div class="table-scroll"><table class="pick-table">
		<thead><tr>
			<th><button onclick={() => pickSortBy('name')}>Skill {pickSort === 'name' ? (pickSortDir > 0 ? '▲' : '▼') : ''}</button></th>
			<th><button onclick={() => pickSortBy('subject')}>Subject {pickSort === 'subject' ? (pickSortDir > 0 ? '▲' : '▼') : ''}</button></th>
			<th><button onclick={() => pickSortBy('state')}>State {pickSort === 'state' ? (pickSortDir > 0 ? '▲' : '▼') : ''}</button></th>
			<th><button onclick={() => pickSortBy('best')}>Best {pickSort === 'best' ? (pickSortDir > 0 ? '▲' : '▼') : ''}</button></th>
			<th></th>
		</tr></thead>
		<tbody>
			{#each pickRows() as s}
				<tr>
					<td><strong>{s.name}</strong>{#if s.appropriate} <span class="chip solid">on your trail</span>{/if}</td>
					<td>{subjectLabel(s.subject)}</td>
					<td><span class="chip {s.state}">{s.state === 'practising' || s.state === 'introduced' || s.state === 'shaky' ? 'learning' : s.state}</span></td>
					<td>{s.best_accuracy == null ? '—' : Math.round(s.best_accuracy * 100) + '%'}</td>
					<td><button class="primary big" onclick={() => startSet(s.slug, false)}>▶ Start</button></td>
				</tr>
			{/each}
		</tbody>
	</table></div>
	{#if !pickRows().length}<p class="muted">Nothing matches — try Show more or clear the search.</p>{/if}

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
	{@render teacherCrumbs(
		parentLevel === 'home' ? [{ label: '👨‍👩‍👧 Parent' }]
		: parentLevel === 'add-child' ? [
			{ label: '👨‍👩‍👧 Parent', href: '#parent' }, { label: 'Add a child' }]
		: parentLevel === 'reward-new' ? [
			{ label: '👨‍👩‍👧 Parent', href: '#parent' },
			{ label: 'Reward store' }, { label: 'New reward' }]
		: [
			{ label: '👨‍👩‍👧 Parent', href: '#parent' },
			{ label: 'Reward store' },
			{ label: detailReward?.name ?? 'Reward' },
			...(parentLevel === 'reward-edit' ? [{ label: 'Edit' }] : [])])}
	<h1>👨‍👩‍👧 Parent</h1>
	{#if parentLevel === 'add-child'}
	<div class="panel">
		<div class="row" style="justify-content:space-between;align-items:center">
			<h2>Add a child</h2>
			<button onclick={() => (parentLevel = 'home')}>Cancel</button>
		</div>
		<h3 class="form-section">Student details</h3>
		<div class="edit-form">
			<label>Display name <input bind:value={newStudent.display_name} /></label>
			<label>Avatar <AvatarPicker bind:value={newStudent.avatar} /></label>
			<label>PIN (4+ digits)
				<input inputmode="numeric" bind:value={newStudent.pin} /></label>
		</div>
		<h3 class="form-section form-divider">How they join</h3>
		<SegmentedRadio name="parent-child-path" ariaLabel="How to add a child"
			bind:value={parentChildPath}
			options={[
				{ value: 'create', label: 'Create / pick' },
				{ value: 'username', label: 'Invite username' },
				{ value: 'email', label: 'Invite email' }
			]} />
		{#if parentChildPath === 'create'}
			{#if auth.me?.mode === 'janus'}
				<div class="edit-form">
					{#if unlinked.length}
						<label>Janus student waiting to be linked
							<select onchange={(e) => pickUnlinked(e.currentTarget.value)}>
								<option value="">Pick a Janus student…</option>
								{#each unlinked as u}
									<option value={u.sub}>{u.display_name || u.username} ({u.username || u.sub})</option>
								{/each}
							</select>
						</label>
					{/if}
					<label>…or Janus sub (optional — leave blank to create
						the profile now and link later)
						<input bind:value={newStudent.janus_sub} /></label>
				</div>
			{/if}
			<div class="row">
				<button class="primary" onclick={() => addStudent('parent')}>Create</button>
			</div>
		{:else}
			<div class="edit-form">
				{#if parentChildPath === 'username'}
					<label>Janus username <input bind:value={parentInviteForm.username} /></label>
				{:else}
					<label>Email <input type="email" bind:value={parentInviteForm.email} /></label>
				{/if}
			</div>
			<p class="muted">Creates an invite link to copy and send yourself
				(Basecamp sends no email). When they claim it, the student
				is linked to you; a Janus admin must still grant the
				student role in Janus.</p>
			<div class="row">
				<button class="primary" onclick={inviteChild}>Create invite link</button>
			</div>
		{/if}
	</div>
	{:else if parentLevel === 'reward' && detailReward}
		<div class="panel">
			<div class="row" style="justify-content:space-between;align-items:center">
				<h2>{detailReward.name}{#if !detailReward.active} (off){/if}</h2>
				<div class="row">
					<button class="primary" onclick={() => {
						rewardForm = { ...detailReward }; parentLevel = 'reward-edit';
					}}>Edit reward</button>
					<button onclick={() => deleteReward(detailReward.id)}>Off</button>
				</div>
			</div>
			<table><tbody>
				<tr><th>Name</th><td>{detailReward.name}</td></tr>
				<tr><th>Price</th><td>{detailReward.price} 🪙</td></tr>
				<tr><th>≈ days of plans</th><td>{detailReward.days_of_plans}</td></tr>
				<tr><th>Stock</th><td>{detailReward.stock === -1 ? 'unlimited' : detailReward.stock}</td></tr>
				<tr><th>Cooldown days</th><td>{detailReward.cooldown_days}</td></tr>
				<tr><th>Active</th><td>{detailReward.active ? 'yes' : 'no (off)'}</td></tr>
			</tbody></table>
			<p><button onclick={() => (parentLevel = 'home')}>← Reward store</button></p>
		</div>
	{:else if parentLevel === 'reward-new' || parentLevel === 'reward-edit'}
		<div class="panel">
			<h2>{parentLevel === 'reward-new' ? 'New' : 'Edit'} reward</h2>
			<div class="edit-form">
				<label>Name <input bind:value={rewardForm.name} /></label>
				<label>Price (capers) <input type="number" bind:value={rewardForm.price} /></label>
				<label>Stock (-1 = unlimited) <input type="number" bind:value={rewardForm.stock} /></label>
				<label>Cooldown days <input type="number" bind:value={rewardForm.cooldown_days} /></label>
			</div>
			<div class="row">
				<button class="primary" onclick={saveReward}>Save reward</button>
				<button onclick={() => (parentLevel = parentLevel === 'reward-edit' ? 'reward' : 'home')}>Cancel</button>
			</div>
		</div>
	{:else}
	<p>{@render daysLeft(parentData.calendar)}</p>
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
		<button class="primary" onclick={() => (parentLevel = 'add-child')}>Add a child</button>
		{#if selectedChild}<button onclick={() => startChat(selectedChild)}>🔥 Start a campfire chat</button>{/if}
		<button onclick={() => (view = 'forum')}>🔥 Campfire boards</button>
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
		{@render reportCard(child)}
		<div class="grid">
			<div class="panel">
				<h2>Daily goals</h2>
				<p class="muted">Default 30 minutes total. Raise toward
					30 per subject as the habit sticks. Credit is weighted
					frontier work — easy repeats stop counting.</p>
				<p class="muted small">Plan subjects — minutes per subject in the daily plan.
					Zero drops a subject from the plan.</p>
				{#each subjectRecords as sub}
					<label>{sub.icon} {sub.name} minutes
						<input type="number" min="0" max="120"
							value={goalSubjects[sub.slug] ?? 0}
							onchange={(e) => (goalSubjects[sub.slug] =
								Number(e.currentTarget.value) || 0)} /></label>
				{/each}
				<label>Days/week <input type="number" bind:value={goalsForm.days_per_week} /></label>
				<label>🎒 Backpack hiking goal (weighted trail minutes; 0 = off)
					<input type="number" min="0" max="120" bind:value={goalsForm.backpack_minutes} /></label>
				<p class="muted small">Backpack subjects follow the plan subjects above.
					Your child packs sets within them and chooses up to this many minutes.</p>
				<p><button class="primary" onclick={saveGoals}>Save goals</button></p>
				<h3>Recommend a set</h3>
				{@render assignPicker(child, 'parent')}
				<h3>Reset PIN</h3>
				<div class="row">
					<input placeholder="New PIN" inputmode="numeric" bind:value={resetPin} />
					<button onclick={() => doResetPin('parent')}>Reset</button>
				</div>
			</div>
			<div class="panel">
				<div class="row" style="justify-content:space-between;align-items:center">
					<h2>Reward store</h2>
					<button class="primary" onclick={() => {
						rewardForm = { id: 0, name: '', price: 50, stock: -1, cooldown_days: 0 };
						parentLevel = 'reward-new';
					}}>New reward</button>
				</div>
				<table>
					<thead><tr><th>Reward</th><th>Price</th><th>≈ days of plans</th><th></th></tr></thead>
					<tbody>
						{#each rewards as r}
							<tr class="clickable" onclick={() => { detailRewardId = r.id; parentLevel = 'reward'; }}>
								<td>{r.name}{#if !r.active} (off){/if}</td>
								<td>{r.price} 🪙</td><td>{r.days_of_plans}</td>
								<td><button onclick={(e) => { e.stopPropagation(); deleteReward(r.id); }}>Off</button></td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		</div>
	{/if}
	{/if}
	{@render invitesPanel()}

{:else if view === 'teacher' && teacherData}
	{@render teacherCrumbs(
		teacherLevel === 'list' ? [{ label: '🍎 Teacher' }]
		: teacherLevel === 'new-classroom' ? [
			{ label: '🍎 Teacher', href: '#teacher' },
			{ label: 'New classroom' }]
		: teacherLevel === 'edit-classroom' ? [
			{ label: '🍎 Teacher', href: '#teacher' },
			{ label: classroom?.name ?? 'Classroom', href: classroomHash() },
			{ label: 'Edit' }]
		: teacherLevel === 'classroom' ? [
			{ label: '🍎 Teacher', href: '#teacher' },
			{ label: classroom?.name ?? 'Classroom' }]
		: teacherLevel === 'add-student' ? [
			{ label: '🍎 Teacher', href: '#teacher' },
			{ label: classroom?.name ?? 'Classroom', href: classroomHash() },
			{ label: 'Add student' }]
		: [
			{ label: '🍎 Teacher', href: '#teacher' },
			{ label: classroom?.name ?? 'Classroom', href: classroomHash() },
			...(teacherLevel === 'edit-student'
				? [{ label: rosterStudent?.display_name ?? 'Student', href: studentHash(rosterStudentId) },
					{ label: 'Edit' }]
				: [{ label: rosterStudent?.display_name ?? 'Student' }])])}

	{#if teacherLevel === 'list'}
		<h1>🍎 Teacher</h1>
		<p>{@render daysLeft(teacherData.calendar)}
		{#each teacherData.schools ?? [] as sc}
			<span class="chip">🏫 {sc.name} · {sc.board_name}{#if sc.is_primary} (primary){/if}</span>
		{/each}</p>
		<div class="panel">
			<div class="row" style="justify-content:space-between;align-items:center">
				<h2>Classrooms</h2>
				<button class="primary" onclick={() => goTeacher('#teacher/new-classroom')}>New classroom</button>
			</div>
			<div class="row" role="tablist" aria-label="Classroom status">
				<button role="tab" aria-selected={classroomTab === 'current'}
					class:primary={classroomTab === 'current'}
					onclick={() => (classroomTab = 'current')}>Current classes</button>
				<button role="tab" aria-selected={classroomTab === 'previous'}
					class:primary={classroomTab === 'previous'}
					onclick={() => (classroomTab = 'previous')}>Previous classes</button>
				<label>School year
					<select bind:value={classroomYearFilter}>
						<option value={0}>All years</option>
						{#each schoolYears as y}<option value={y.id}>{y.label}</option>{/each}
					</select>
				</label>
			</div>
			{#if classroomsError}
				<p class="muted">Classrooms are not available right now ({classroomsError}).</p>
			{:else if classrooms.filter((c: any) =>
					(classroomTab === 'previous' ? c.status === 'closed' : c.status !== 'closed') &&
					(!classroomYearFilter || c.school_year_id === classroomYearFilter)).length === 0}
				<p class="muted">{classroomTab === 'previous'
					? 'No previous (closed) classes here.'
					: 'No current classrooms yet — create the first one.'}</p>
			{:else}
				<table>
					<thead><tr><th>Classroom</th><th>School</th><th>Board</th><th>School year</th><th>Room</th><th>Students</th><th>Status</th></tr></thead>
					<tbody>
						{#each classrooms.filter((c: any) =>
							(classroomTab === 'previous' ? c.status === 'closed' : c.status !== 'closed') &&
							(!classroomYearFilter || c.school_year_id === classroomYearFilter)) as c}
							<tr class="clickable" onclick={() => goTeacher(`#teacher/classroom/${c.id}`)}>
								<td>{c.name}</td>
								<td>{c.school_name || '—'}</td>
								<td>{c.board_name || '—'}</td>
								<td>{c.school_year_label || '—'}</td>
								<td>{[c.floor && `Floor ${c.floor}`, c.room_number && `Room ${c.room_number}`]
									.filter(Boolean).join(' · ') || '—'}</td>
								<td>{c.student_count}</td>
								<td><span class="chip {c.status === 'closed' ? 'shaky' : 'solid'}">{c.status === 'closed' ? 'closed' : 'active'}</span></td>
							</tr>
						{/each}
					</tbody>
				</table>
			{/if}
		</div>
		{@render invitesPanel()}

	{:else if teacherLevel === 'new-classroom'}
		<h1>New classroom</h1>
		<div class="panel">
			<div class="edit-form">
				<label>Name <input bind:value={newClassroomName}
					onkeydown={(e) => e.key === 'Enter' && createClassroom()} /></label>
				<label>School year
					<select bind:value={newClassroomYear}>
						{#each schoolYears as y}<option value={y.id}>{y.label}</option>{/each}
					</select>
				</label>
				<label>School
					<select bind:value={newClassroomSchool}>
						{#each mySchools as sc}<option value={sc.id}>{sc.name} · {sc.board_name}</option>{/each}
					</select>
				</label>
			</div>
			<div class="row">
				<button class="primary" onclick={createClassroom}>Create classroom</button>
				<button onclick={() => goTeacher('#teacher')}>Cancel</button>
			</div>
		</div>

	{:else if teacherLevel === 'edit-classroom' && classroom}
		<h1>Edit {classroom.name}</h1>
		<div class="panel">
			<table><tbody>
				<tr><th>Name</th><td>{classroom.name}</td></tr>
				<tr><th>School year</th><td>{classroom.school_year_label || '—'}</td></tr>
				<tr><th>School</th><td>{classroom.school_name || '—'}</td></tr>
				<tr><th>School board</th><td>{classroom.board_name || '—'}</td></tr>
				<tr><th>Floor</th><td>{classroom.floor || '—'}</td></tr>
				<tr><th>Room number</th><td>{classroom.room_number || '—'}</td></tr>
				<tr><th>Description</th><td>{classroom.description || '—'}</td></tr>
				<tr><th>Google Classroom</th><td>{#if classroom.google_classroom_url}
					<a href={classroom.google_classroom_url} target="_blank" rel="noopener noreferrer">Open in Google Classroom ↗</a>
					{:else}—{/if}</td></tr>
				<tr><th>Status</th><td>{classroom.status === 'closed' ? 'closed (complete)' : 'active'}</td></tr>
			</tbody></table>
			<div class="row">
				{#if classroom.status === 'closed'}
					<button class="primary" onclick={() => setClassroomStatus('active')}>Reopen classroom</button>
				{:else}
					<button class="primary" onclick={() => goTeacher(`${classroomHash()}/edit`)}>Edit classroom</button>
					<button onclick={() => setClassroomStatus('closed')}>Mark complete (close)</button>
				{/if}
				<button onclick={deleteClassroom}>Delete classroom</button>
			</div>
		</div>

		<div class="panel">
			<div class="row" style="justify-content:space-between">
				<h2>Students</h2>
{#if classroom.status !== 'closed'}
					<button class="primary" onclick={() => goTeacher(`${classroomHash()}/add-student`)}>
						Add student</button>
				{/if}
			</div>
			{#if classroom.students?.length >= 2 && classroom.status !== 'closed'}
				<div class="row">
					<span>🔥 Pair campfire chat:</span>
					<select bind:value={pairA} aria-label="First student">
						<option value={0}>Pick student…</option>
						{#each classroom.students as s}<option value={s.id}>{s.avatar} {s.display_name}</option>{/each}
					</select>
					<select bind:value={pairB} aria-label="Second student">
						<option value={0}>Pick student…</option>
						{#each classroom.students as s}<option value={s.id}>{s.avatar} {s.display_name}</option>{/each}
					</select>
					<button disabled={!pairA || !pairB || pairA === pairB} onclick={pairChat}>Start paired chat</button>
					<button onclick={async () => { try {
						await post('/api/forum/boards', { classroom_id: classroom.id,
							title: classroom.name + ' discussion', description: '' });
						view = 'forum';
					} catch (e: any) { error = e.message; } }}>🔥 Campfire board</button>
				</div>
			{/if}
			{#if classroom.students?.length}
				<table>
					<thead><tr><th>Student</th><th>Parents</th><th></th></tr></thead>
					<tbody>
						{#each classroom.students as s}
							<tr class="clickable" onclick={() => goTeacher(studentHash(s.id))}>
								<td>{s.avatar} {s.display_name}</td>
								<td>
									{#if s.parents?.length}
										{s.parents.map((p: any) => p.display_name || p.username || p.sub).join(', ')}
									{:else}<span class="muted">none linked</span>{/if}
								</td>
								<td><button onclick={(e) => { e.stopPropagation(); removeFromClassroom(s.id); }}>Remove</button></td>
							</tr>
						{/each}
					</tbody>
				</table>
			{:else}
				<p class="muted">No students in this classroom yet.</p>
			{/if}
		</div>

	{:else if teacherLevel === 'student' && classroom && rosterStudent}
		<!-- Read-only detail: all editing lives in the left-tab editor
		     (Student | Parents), reached by the one Edit action. -->
		<div class="row" style="justify-content:space-between;align-items:center">
			<h1>{rosterStudent.avatar} {rosterStudent.display_name}</h1>
			<span class="row"><button onclick={() => startChat(rosterStudentId)}>🔥 Start a campfire chat</button>
			<button class="primary" onclick={() => goTeacher(`${studentHash(rosterStudentId)}/edit`)}>
				Edit student</button></span>
		</div>
		<div class="panel">
			<h2>Student details</h2>
			<table>
				<tbody>
					<tr><th>Display name</th><td>{rosterStudent.display_name}</td></tr>
					<tr><th>Avatar</th><td>{rosterStudent.avatar}</td></tr>
					<tr><th>PIN</th><td>{rosterStudent.pin_set ? 'set' : 'not set'}</td></tr>
					<tr><th>Janus account</th><td>
						{#if rosterStudent.janus_linked}<span class="chip">linked</span>
						{:else}<span class="muted">waiting to be linked</span>{/if}</td></tr>
					<tr><th>Classroom</th><td>{classroom.name}</td></tr>
					{#if rosterStudent.created_at}
						<tr><th>Created</th><td>{fmtWhen(rosterStudent.created_at)}</td></tr>
					{/if}
				</tbody>
			</table>
		</div>
		<div class="panel">
			<h2>Parents</h2>
			{#if rosterStudent.parents?.length}
				<table>
					<thead><tr><th>Parent</th><th>Username</th></tr></thead>
					<tbody>
						{#each rosterStudent.parents as p}
							<tr><td>{p.display_name || p.username || p.sub}</td>
								<td>{p.username || '—'}</td></tr>
						{/each}
					</tbody>
				</table>
			{:else}
				<p class="muted">No parent linked yet.</p>
			{/if}
		</div>
		{#if child && child.id === rosterStudentId}
			{@render reportCard(child)}
			<div class="panel">
				<h2>Actions</h2>
				<!-- Assigning work is a teacher action on the read-only
				     detail; credential changes (Reset PIN) live in
				     Edit student → Student tab with the tombstone. -->
				<h3>Assign a set</h3>
				{@render assignPicker(child, 'teacher')}
			</div>
		{/if}

	{:else if (teacherLevel === 'add-student' || teacherLevel === 'edit-student') && classroom}
		<h1>{teacherLevel === 'add-student' ? 'Add student'
			: `Edit ${rosterStudent?.display_name ?? 'student'}`}</h1>
		<div class="settings-layout">
			<div class="settings-nav" role="tablist" aria-label="Student sections">
			<button role="tab" aria-selected={teacherTab === 'student'}
				class:active={teacherTab === 'student'}
				onclick={() => { teacherTab = 'student';
					if (teacherLevel === 'edit-student') goTeacher(`${studentHash(rosterStudentId)}/edit`); }}>Student</button>
			<button role="tab" aria-selected={teacherTab === 'parent'}
				class:active={teacherTab === 'parent'}
				onclick={() => { teacherTab = 'parent';
					if (teacherLevel === 'edit-student') goTeacher(`${studentHash(rosterStudentId)}/edit/parent`); }}>Parents</button>
		</div>
		<div class="settings-content">
				<div class="panel" role="tabpanel" hidden={teacherTab !== 'student'}>
					{#if teacherLevel === 'edit-student' && rosterStudent}
						<h2>Student</h2>
						<h3 class="form-section">Student details</h3>
						<div class="edit-form">
							<label>Display name <input bind:value={editStudentForm.display_name} /></label>
							<label>Avatar <AvatarPicker bind:value={editStudentForm.avatar} /></label>
						</div>
						<div class="row">
							<button class="primary" onclick={saveStudentProfile}>Save student</button>
							<button onclick={() => goTeacher(studentHash(rosterStudentId))}>Done</button>
						</div>
						<h3>Reset PIN</h3>
						<div class="row">
							<input placeholder="New PIN" inputmode="numeric" bind:value={resetPin} />
							<button onclick={() => doResetPin('teacher')}>Reset</button>
						</div>
						<h3>Janus account</h3>
						{#if rosterStudent.janus_linked}
							<p><span class="chip">linked</span>
								<span class="muted">This profile is bound to a Janus account.</span></p>
						{:else if auth.me?.mode === 'janus'}
							<p class="muted">Not linked yet — the PIN cannot log in
								until this profile is bound to a Janus account
								holding the student role.</p>
							<div class="edit-form">
								{#if unlinked.length}
									<label>Janus student waiting to be linked
										<select bind:value={linkStudentSub}>
											<option value="">Pick a Janus student…</option>
											{#each unlinked as u}
												<option value={u.sub}>{u.display_name || u.username} ({u.username || u.sub})</option>
											{/each}
										</select>
									</label>
								{/if}
								<label>…or Janus account id
									<input bind:value={linkStudentSub} /></label>
							</div>
							<div class="row">
								<button class="primary" onclick={linkStudentJanus}>Link Janus account</button>
							</div>
						{:else}
							<p class="muted">Standalone mode — no Janus account needed.</p>
						{/if}
					{:else}
						<h2>Add a student to {classroom.name}</h2>
						{#if addableRosterStudents.length}
							<h3>Add an existing roster student</h3>
							<div class="row">
								<select bind:value={rosterAddId} aria-label="Roster student to add">
									<option value={0}>Pick a student…</option>
									{#each addableRosterStudents as c}
										<option value={c.id}>{c.avatar} {c.display_name}</option>
									{/each}
								</select>
								<button onclick={addExistingToClassroom}>Add to classroom</button>
							</div>
							<h3 class="form-section form-divider">Or add a new student</h3>
						{/if}
						<h3 class="form-section">Student details</h3>
						<div class="edit-form">
							<label>Display name <input bind:value={classStudentForm.display_name} /></label>
							<label>Avatar <AvatarPicker bind:value={classStudentForm.avatar} /></label>
							<label>PIN (4+ digits)
								<input inputmode="numeric" bind:value={classStudentForm.pin} /></label>
						</div>
						<h3 class="form-section form-divider">How they join</h3>
						<SegmentedRadio name="class-student-path" ariaLabel="How to add a student"
							bind:value={classStudentPath}
							options={[
								{ value: 'unlinked', label: 'Pick existing' },
								{ value: 'create', label: 'Create profile' },
								{ value: 'username', label: 'Invite username' },
								{ value: 'email', label: 'Invite email' }
							]} />
						<div class="edit-form">
							{#if classStudentPath === 'unlinked'}
								<label>Janus student waiting to be linked
									{#if unlinked.length}
										<select onchange={(e) => {
											const u = unlinked.find((x) => x.sub === e.currentTarget.value);
											classStudentForm.janus_sub = u?.sub ?? '';
											if (u && !classStudentForm.display_name)
												classStudentForm.display_name = u.display_name || u.username || '';
										}}>
											<option value="">Pick a Janus student…</option>
											{#each unlinked as u}
												<option value={u.sub}>{u.display_name || u.username} ({u.username || u.sub})</option>
											{/each}
										</select>
									{:else}
										<span class="muted">No Janus students are waiting to be linked
											{auth.me?.mode !== 'janus' ? '(standalone demo)' : ''}
											— create a profile, or invite by username or email.</span>
									{/if}
								</label>
							{:else if classStudentPath === 'username'}
								<label>Janus username <input bind:value={classStudentForm.username} /></label>
							{:else if classStudentPath === 'email'}
								<label>Email <input type="email" bind:value={classStudentForm.email} /></label>
							{:else}
								<p class="muted">Creates the profile now and enrols
									them here. {auth.me?.mode === 'janus'
										? 'Link their Janus account later from the student page (Edit → Student); until then the PIN above cannot log in yet.'
										: 'The PIN above works for shared-device login straight away.'}</p>
							{/if}
						</div>
						{#if classStudentPath === 'username' || classStudentPath === 'email'}
							<p class="muted">You get a link to copy and send yourself
								(Basecamp sends no email); claiming enrols them here.
								A Janus admin must still grant the student role in Janus.</p>
						{/if}
						<div class="row">
							<button class="primary" onclick={addStudentToClassroom}>
								{classStudentPath === 'unlinked' ? 'Link & add'
									: classStudentPath === 'create' ? 'Create & add'
									: 'Create invite link'}</button>
							<button onclick={() => goTeacher(classroomHash())}>Cancel</button>
						</div>
					{/if}
				</div>

				<div class="panel" role="tabpanel" hidden={teacherTab !== 'parent'}>
					{#if teacherLevel === 'add-student' || !rosterStudent}
						<h2>Parents</h2>
						<p class="muted">Add the student first — then this tab links
							or invites their parents (more than one is normal).
							You will land here automatically.</p>
					{:else}
						{@const pendingParents = invites.filter((i: any) =>
							i.role === 'parent' && i.student_id === rosterStudentId
							&& i.status === 'pending')}
						{@const parentCount = (rosterStudent.parents?.length ?? 0)
							+ pendingParents.length}
						<h2>Parents of {rosterStudent.display_name}
							{#if parentCount}<span class="chip">{parentCount}</span>{/if}</h2>
						<p class="muted">A student can have more than one parent
							or guardian — add as many as needed; each linked
							parent sees {rosterStudent.display_name} when they
							log in.</p>
						{#if parentCount}
							<table>
								<thead><tr><th>Parent</th><th>Username / email</th>
									<th>Status</th><th></th></tr></thead>
								<tbody>
									{#each rosterStudent.parents ?? [] as p}
										<tr>
											<td>{p.display_name || p.username || p.sub}</td>
											<td>{p.username || '—'}</td>
											<td><span class="chip">linked</span></td>
											<td><button onclick={() => unlinkParent(rosterStudentId, p.sub)}>Unlink</button></td>
										</tr>
									{/each}
									{#each pendingParents as inv}
										<tr>
											<td>{inv.display_name || inv.username || inv.email}</td>
											<td>{inv.email || inv.username || '—'}</td>
											<td><span class="chip">invited</span></td>
											<td><button onclick={() => revokeInvite(inv.id)}>Revoke invite</button></td>
										</tr>
									{/each}
								</tbody>
							</table>
						{:else}
							<p class="muted">No parent linked or invited yet.</p>
						{/if}
						{#if parentAdded && parentAddedFor === rosterStudentId}
							<div class="invite-link" role="status">
								<p>✓ {parentAdded}</p>
								<div class="row">
									<button class="primary" onclick={addAnotherParent}>
										Add another parent</button>
									<button onclick={() => { parentAdded = ''; parentAddedFor = 0; }}>
										That's everyone</button>
								</div>
							</div>
						{/if}
						<h3 class="form-section form-divider" id="add-parent-heading"
							tabindex="-1">{parentCount ? 'Add another parent' : 'Add a parent'} — how they join</h3>
						<SegmentedRadio name="parent-path" ariaLabel="How to add a parent"
							bind:value={parentPath}
							options={[
								{ value: 'known', label: 'Pick existing' },
								{ value: 'username', label: 'Invite username' },
								{ value: 'email', label: 'Invite email' }
							]} />
						<div class="edit-form">
							{#if parentPath === 'known'}
								{@const linkableParents = knownParents.filter((p: any) =>
									!(rosterStudent.parents ?? []).some((x: any) => x.sub === p.sub))}
								<label>Known parent
									{#if parentsError}
										<span class="muted">Known parents are not available right now ({parentsError}).</span>
									{:else if linkableParents.length}
										<select bind:value={parentForm.sub}>
											<option value="">Pick a parent…</option>
											{#each linkableParents as p}
												<option value={p.sub}>{p.display_name || p.username} ({p.username || p.sub})</option>
											{/each}
										</select>
									{:else if knownParents.length}
										<span class="muted">Every known parent is already
											linked to {rosterStudent.display_name} — invite
											another by username or email.</span>
									{:else}
										<span class="muted">No known parents yet — invite by username or email.</span>
									{/if}
								</label>
							{:else}
								<label>Display name (optional)
									<input bind:value={parentForm.display_name} /></label>
								{#if parentPath === 'username'}
									<label>Janus username <input bind:value={parentForm.username} /></label>
								{:else}
									<label>Email <input type="email" bind:value={parentForm.email} /></label>
								{/if}
							{/if}
						</div>
						{#if parentPath !== 'known'}
							<p class="muted">You get a link to copy and send yourself
								(Basecamp sends no email); claiming links them to
								{rosterStudent.display_name}. A Janus admin must still
								grant the parent role in Janus.</p>
						{/if}
						<div class="row">
							<button class="primary" onclick={addParentToStudent}>
								{parentPath === 'known' ? 'Link parent' : 'Create invite link'}</button>
							<button onclick={() => goTeacher(studentHash(rosterStudentId))}>Done</button>
						</div>
					{/if}
				</div>
			</div>
		</div>
		{@render invitesPanel()}
	{/if}

{:else if view === 'content'}
	{@render teacherCrumbs([
		{ label: '✏️ Content', ...(contentLevel !== 'list' ? { href: contentHash(contentTab) } : {}) },
		{ label: contentTab === 'skills' ? 'Skills' : contentTab === 'subjects' ? 'Subjects' : contentTab === 'curriculum' ? 'Curriculum' : contentTab === 'words' ? 'Words' : 'Templates',
			...(contentLevel !== 'list' ? { href: contentHash(contentTab) } : {}) },
		...(contentLevel === 'skill' || contentLevel === 'skill-edit'
			? [{ label: detailSkill?.name ?? detailSkillSlug,
				...(contentLevel === 'skill-edit' ? { href: contentHash('skills', `/${detailSkillSlug}`) } : {}) }]
			: contentLevel === 'skill-new' ? [{ label: 'New skill' }]
			: contentLevel === 'word' || contentLevel === 'word-edit'
				? [{ label: detailWord,
					...(contentLevel === 'word-edit' ? { href: contentHash('words', `/${encodeURIComponent(detailWord)}`) } : {}) }]
			: contentLevel === 'word-new' ? [{ label: 'New word' }]
			: contentLevel === 'subject' || contentLevel === 'subject-edit'
				? [{ label: detailSubject?.name ?? detailSubjectSlug,
					...(contentLevel === 'subject-edit' ? { href: contentHash('subjects', `/${detailSubjectSlug}`) } : {}) }]
			: contentLevel === 'subject-new' ? [{ label: 'New subject' }]
			: contentLevel === 'curriculum' || contentLevel === 'curriculum-edit'
				? [{ label: detailCurriculum?.title ?? 'Entry',
					...(contentLevel === 'curriculum-edit' ? { href: contentHash('curriculum', `/${detailCurriculumId}`) } : {}) }]
			: contentLevel === 'curriculum-new' ? [{ label: 'New entry' }]
			: contentLevel === 'template' ? [{ label: detailTemplate?.label ?? detailTemplateId }]
			: []),
		...(contentLevel.endsWith('-edit') ? [{ label: 'Edit' }] : []),
	])}
	<h1>✏️ Content</h1>
	<p class="muted">A <strong>skill</strong> is data: a template instance plus curriculum
		metadata. A <strong>template</strong> is code: activity type + generator + parameter
		schema. {canWriteContent ? 'Your edits land in the user layer; seed files stay untouched.'
			: 'You have read access — browse and preview before assigning.'}</p>
	<div class="settings-layout">
		<div class="settings-nav" role="tablist" aria-label="Content sections">
			<button role="tab" aria-selected={contentTab === 'skills'}
				class:active={contentTab === 'skills'}
				onclick={() => goContent('skills')}>Skills</button>
			<button role="tab" aria-selected={contentTab === 'subjects'}
				class:active={contentTab === 'subjects'}
				onclick={() => goContent('subjects')}>Subjects</button>
			<button role="tab" aria-selected={contentTab === 'curriculum'}
				class:active={contentTab === 'curriculum'}
				onclick={() => goContent('curriculum')}>Curriculum</button>
			<button role="tab" aria-selected={contentTab === 'words'}
				class:active={contentTab === 'words'}
				onclick={() => goContent('words')}>Words</button>
			<button role="tab" aria-selected={contentTab === 'templates'}
				class:active={contentTab === 'templates'}
				onclick={() => goContent('templates')}>Templates</button>
		</div>
		<div class="settings-content">
		{#if contentTab === 'skills'}
			{#if (contentLevel === 'skill-edit' || contentLevel === 'skill-new') && skillForm}
				<div class="panel">
					<h2>{contentLevel === 'skill-new' ? 'New skill' : `Edit ${skillForm.slug}`}</h2>
					<div class="edit-form">
						<label>Name <input bind:value={skillForm.name} /></label>
						{#if contentLevel === 'skill-new'}
							<label>Slug <input bind:value={skillForm.slug} placeholder="blank = from name" /></label>
						{/if}
						<label>Subject
							<select bind:value={skillForm.subject}>
								{#each subjectRecords as sub}
									<option value={sub.slug}>{sub.icon} {sub.name}</option>
								{/each}
							</select>
						</label>
						<label>Strand <input bind:value={skillForm.strand} list="strand-list"
							placeholder="B. Number" />
							<datalist id="strand-list">
								{#each subjectRecords.find((x: any) => x.slug === skillForm.subject)?.strands ?? [] as st}
									<option value={st}></option>
								{/each}
							</datalist>
						</label>
						<label>Nominal grade (adults only)
							<select bind:value={skillForm.grade}>
								{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}
									<option value={g}>Grade {g}</option>
								{/each}
							</select>
						</label>
						<label>Expectation tag <input bind:value={skillForm.expectation}
							placeholder="B2 Operations" /></label>
						<label class="wide">Template
							<select bind:value={skillForm.template_id}
								onchange={applyTemplateDefaults}>
								{#each contentTemplates as t}
									<option value={t.id}>{t.label} — {t.activity} · v{t.version}</option>
								{/each}
							</select>
						</label>
						{#if formTemplate}
							<p class="muted wide">{formTemplate.description}
								Activity: <code>{formTemplate.activity}</code> ·
								generator: <code>{formTemplate.op || '—'}</code> ·
								version {formTemplate.version}</p>
							{#each formTemplate.fields as f}
								<label>{f.label}
									<input value={paramText(f.key)}
										inputmode={f.kind === 'int' ? 'numeric' : undefined}
										onchange={(e) => setParam(f, e.currentTarget.value)} />
									{#if f.help}<span class="muted small">{f.help}</span>{/if}
									{#if f.min != null}<span class="muted small">{f.min}–{f.max}</span>{/if}
								</label>
							{/each}
						{/if}
						<label class="wide">Prerequisites
							<select multiple size="6" bind:value={skillForm.prereqs}>
								{#each topoOrder(contentSkills.filter((x: any) => x.slug !== skillForm.slug)) as x}
									<option value={x.slug}>{x.name} (grade {x.grade})</option>
								{/each}
							</select>
							<span class="muted small">Ctrl/Cmd-click for several. Cycles are refused.</span>
						</label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveSkill}>Save skill</button>
						<button onclick={() => goContent('skills',
							skillForm.slug ? `/${skillForm.slug}` : '')}>Cancel</button>
					</div>
				</div>
			{:else if contentLevel === 'skill' && detailSkill}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailSkill.name}</h2>
						{#if canWriteContent}
							<button class="primary"
								onclick={() => goContent('skills', `/${detailSkill.slug}/edit`)}>Edit skill</button>
						{/if}
					</div>
					{#if detailSkill.needs_review}
						<p class="warn">⚠️ Authored against template v{detailSkill.template_version};
							current is v{detailSkill.template_current_version}. It keeps working —
							review when convenient.</p>
					{/if}
					<table><tbody>
						<tr><th>Slug</th><td><code>{detailSkill.slug}</code></td></tr>
						<tr><th>Subject / strand</th><td>{detailSkill.subject} · {detailSkill.strand}</td></tr>
						<tr><th>Nominal grade</th><td>{detailSkill.grade} (adults only)</td></tr>
						<tr><th>Expectation</th><td>{detailSkill.expectation || '—'}</td></tr>
						<tr><th>Template</th><td>
							<button class="linklike"
								onclick={() => goContent('templates', `/${detailSkill.template_id}`)}>
								{detailSkill.template_label}</button>
							<code>{detailSkill.template_id}</code> v{detailSkill.template_version}
							(activity {detailSkill.template})</td></tr>
						<tr><th>Parameters</th><td><code>{JSON.stringify(detailSkill.params)}</code></td></tr>
						<tr><th>Prerequisites</th><td>
							{#each detailSkill.prereqs as p}
								<button class="linklike" onclick={() => goContent('skills', `/${p}`)}>{p}</button>{' '}
							{:else}—{/each}</td></tr>
						<tr><th>Curriculum</th><td>
							{#each curriculumEntries.filter((e: any) =>
								(detailSkill.curriculum_ids ?? []).includes(e.id)) as e}
								<button class="linklike" onclick={() => {
									setJurisdiction(e.jurisdiction);
									goContent('curriculum', `/${e.id}`);
								}}>{e.title}</button>
								<span class="muted">({e.jurisdiction}{e.code ? ` · ${e.code}` : ''})</span><br />
							{:else}—{/each}</td></tr>
						<tr><th>Dependents</th><td>
							{#each detailSkill.dependents as p}
								<button class="linklike" onclick={() => goContent('skills', `/${p}`)}>{p}</button>{' '}
							{:else}—{/each}</td></tr>
					</tbody></table>
					{@render previewPanel('skill', detailSkill.slug)}
					<p><button onclick={() => goContent('skills')}>← All skills</button></p>
				</div>
			{:else}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>Skills ({contentSkills.length})</h2>
						{#if canWriteContent}
							<button class="primary" onclick={() => goContent('skills', '/new')}>New skill</button>
						{/if}
					</div>
					<div class="row">
						<SegmentedRadio name="skill-view" ariaLabel="Skills view" bind:value={skillViewMode}
							options={[{ value: 'flat', label: 'Table' }, { value: 'tree', label: 'Prerequisite tree' }]} />
						{#if skillViewMode === 'tree'}
							<button onclick={() => (collapsedSkills = new Set())}>Expand all</button>
							<button onclick={() => (collapsedSkills = new Set(allParentSlugs(contentSkills)))}>Collapse all</button>
						{:else if skillSortKey}
							<button onclick={() => (skillSortKey = '')}>Reset to prerequisite order</button>
						{/if}
					</div>
					{#if skillViewMode === 'tree'}
						<p class="muted small">Dependents fold under their primary (first)
							prerequisite; other prerequisites show in the row.</p>
					{/if}
					<table>
						<thead><tr>
							<th><button class="linklike" onclick={() => sortSkills('name')}>Skill{skillSortKey === 'name' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
							<th><button class="linklike" onclick={() => sortSkills('subject')}>Subject{skillSortKey === 'subject' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
							<th><button class="linklike" onclick={() => sortSkills('strand')}>Strand{skillSortKey === 'strand' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
							<th><button class="linklike" onclick={() => sortSkills('grade')}>Grade{skillSortKey === 'grade' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
							<th><button class="linklike" onclick={() => sortSkills('template')}>Template{skillSortKey === 'template' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
							<th><button class="linklike" onclick={() => sortSkills('prereqs')}>Prereqs{skillSortKey === 'prereqs' ? (skillSortDir === 1 ? ' ↑' : ' ↓') : ''}</button></th>
						</tr></thead>
						<tbody>
							{#if skillViewMode === 'tree'}
								{#each skillTree as row}
									<tr class="clickable" onclick={() => goContent('skills', `/${row.skill.slug}`)}>
										<td style="padding-left:{0.5 + row.depth * 1.4}rem">
											{#if row.hasChildren}
												<button class="linklike" aria-label="Fold"
													onclick={(e) => { e.stopPropagation(); toggleFold(row.skill.slug); }}>
													{collapsedSkills.has(row.skill.slug) ? '▸' : '▾'}</button>
											{/if}
											{row.skill.name}
											{#if row.skill.needs_review}<span class="badge">needs review</span>{/if}
										</td>
										<td>{row.skill.subject}</td><td>{row.skill.strand}</td>
										<td>{row.skill.grade}</td><td>{row.skill.template_label}</td>
										<td>{row.skill.prereqs.join(', ')}</td>
									</tr>
								{/each}
							{:else}
								{#each sortedSkills as s}
									<tr class="clickable" onclick={() => goContent('skills', `/${s.slug}`)}>
										<td>{s.name}
											{#if s.needs_review}<span class="badge">needs review</span>{/if}</td>
										<td>{s.subject}</td><td>{s.strand}</td><td>{s.grade}</td>
										<td>{s.template_label}</td><td>{s.prereqs.join(', ')}</td>
									</tr>
								{/each}
							{/if}
						</tbody>
					</table>
					{#if canWriteContent}
						<div class="row">
							<button onclick={async () => { await guard(async () => {
								const r = await post('/api/content/reload', {});
								notice = `Reloaded ${r.skills} skills, ${r.words} words.`;
								await loadContent();
							}); }}>Reload from files</button>
							<a class="btn" href="/api/content/export">Export overlay CSV</a>
						</div>
					{/if}
				</div>
			{/if}
		{:else if contentTab === 'subjects'}
			{#if (contentLevel === 'subject-new' || contentLevel === 'subject-edit') && subjectForm}
				<div class="panel">
					<h2>{contentLevel === 'subject-new' ? 'New subject' : `Edit ${subjectForm.slug}`}</h2>
					<div class="edit-form">
						<label>Name <input bind:value={subjectForm.name} /></label>
						{#if contentLevel === 'subject-new'}
							<label>Slug <input bind:value={subjectForm.slug} placeholder="blank = from name" /></label>
						{/if}
						<label>Icon <input bind:value={subjectForm.icon} placeholder="🔬" /></label>
						<label>Sort <input type="number" bind:value={subjectForm.sort} /></label>
						<label class="wide">Description
							<textarea rows="2" bind:value={subjectForm.description}></textarea></label>
						<label class="wide">Strands (one per line)
							<textarea rows="6" bind:value={subjectForm.strandsText}></textarea></label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveSubject}>Save subject</button>
						<button onclick={() => goContent('subjects',
							subjectForm.slug ? `/${subjectForm.slug}` : '')}>Cancel</button>
					</div>
				</div>
			{:else if contentLevel === 'subject' && detailSubject}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailSubject.icon} {detailSubject.name}</h2>
						{#if canWriteContent}
							<button class="primary"
								onclick={() => goContent('subjects', `/${detailSubject.slug}/edit`)}>Edit subject</button>
						{/if}
					</div>
					<p class="muted">{detailSubject.description}</p>
					<table><tbody>
						<tr><th>Slug</th><td><code>{detailSubject.slug}</code></td></tr>
						<tr><th>Skills</th><td>{detailSubject.skill_count}</td></tr>
						<tr><th>Strands</th><td>{detailSubject.strands.join(' · ') || '—'}</td></tr>
					</tbody></table>
					<h3>Skills in this subject</h3>
					{#each topoOrder(contentSkills.filter((x: any) => x.subject === detailSubject.slug)) as sk}
						<p><button class="linklike" onclick={() => goContent('skills', `/${sk.slug}`)}>
							{sk.name}</button> <span class="muted">grade {sk.grade} · {sk.strand}</span></p>
					{:else}<p class="muted">No skills yet.</p>{/each}
					<p><button onclick={() => goContent('subjects')}>← All subjects</button></p>
				</div>
			{:else}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>Subjects ({subjectRecords.length})</h2>
						{#if canWriteContent}
							<button class="primary" onclick={() => goContent('subjects', '/new')}>New subject</button>
						{/if}
					</div>
					<p class="muted">Subjects are data. Music is its own subject here;
						Ontario files it under The Arts.</p>
					<table>
						<thead><tr><th>Subject</th><th>Slug</th><th>Strands</th><th>Skills</th></tr></thead>
						<tbody>
							{#each subjectRecords as sub}
								<tr class="clickable" onclick={() => goContent('subjects', `/${sub.slug}`)}>
									<td>{sub.icon} {sub.name}</td><td><code>{sub.slug}</code></td>
									<td>{sub.strands.length}</td><td>{sub.skill_count}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		{:else if contentTab === 'curriculum'}
			<div class="panel">
				<div class="row" style="justify-content:space-between;align-items:center">
					<label>Province / territory
						<select value={jurisdiction}
							onchange={(e) => setJurisdiction(e.currentTarget.value)}>
							{#each JURISDICTIONS as j}<option value={j}>{j} ({curriculumEntries.filter((e: any) => e.jurisdiction === j).length})</option>{/each}
						</select>
					</label>
					{#if canWriteContent && contentLevel === 'list'}
						<button class="primary" onclick={() => goContent('curriculum', '/new')}>New entry</button>
					{/if}
				</div>
				<p class="muted small">Education is provincial in Canada — reference
					entries are distilled in our own words, with official sources linked.</p>
			</div>
			{#if (contentLevel === 'curriculum-new' || contentLevel === 'curriculum-edit') && curriculumForm}
				<div class="panel">
					<h2>{contentLevel === 'curriculum-new' ? 'New curriculum entry' : 'Edit entry'}</h2>
					<div class="edit-form">
						<label>Jurisdiction
							<select bind:value={curriculumForm.jurisdiction}>
								{#each JURISDICTIONS as j}<option value={j}>{j}</option>{/each}
							</select>
						</label>
						<label>Subject
							<select bind:value={curriculumForm.subject}>
								{#each subjectRecords as sub}
									<option value={sub.slug}>{sub.icon} {sub.name}</option>
								{/each}
							</select>
						</label>
						<label>Grade from
							<select bind:value={curriculumForm.grade_min}>
								{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}<option value={g}>{g}</option>{/each}
							</select>
						</label>
						<label>Grade to
							<select bind:value={curriculumForm.grade_max}>
								{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}<option value={g}>{g}</option>{/each}
							</select>
						</label>
						<label>Strand <input bind:value={curriculumForm.strand} /></label>
						<label>Expectation code <input bind:value={curriculumForm.code}
							placeholder="B2 (blank if unknown)" /></label>
						<label class="wide">Title <input bind:value={curriculumForm.title} /></label>
						<label class="wide">Distilled summary (own words, one bullet per line)
							<textarea rows="6" bind:value={curriculumForm.bullets}></textarea></label>
						<label class="wide">Official source link
							<input bind:value={curriculumForm.source_url} placeholder="https://…" /></label>
						<label><input type="checkbox" bind:checked={curriculumForm.source_verified} /> Source/code verified against official document</label>
						<label class="wide">Linked skills
							<select multiple size="6" bind:value={curriculumForm.skills}>
								{#each topoOrder(contentSkills) as sk}
									<option value={sk.slug}>{sk.name} (grade {sk.grade})</option>
								{/each}
							</select>
						</label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveCurriculum}>Save entry</button>
						<button onclick={() => goContent('curriculum',
							curriculumForm.id ? `/${curriculumForm.id}` : '')}>Cancel</button>
					</div>
				</div>
			{:else if contentLevel === 'curriculum' && detailCurriculum}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailCurriculum.title}</h2>
						{#if canWriteContent}
							<button class="primary"
								onclick={() => goContent('curriculum', `/${detailCurriculum.id}/edit`)}>Edit entry</button>
						{/if}
					</div>
					<p class="muted">{detailCurriculum.jurisdiction} · {detailCurriculum.subject} ·
						grades {detailCurriculum.grade_min}–{detailCurriculum.grade_max} ·
						{detailCurriculum.strand}{detailCurriculum.code ? ` · ${detailCurriculum.code}` : ''}
						{#if !detailCurriculum.source_verified}
							<span class="badge">code/source unverified</span>{/if}</p>
					<ul>
						{#each detailCurriculum.bullets.split('\n').filter(Boolean) as b}
							<li>{b.replace(/^•\s*/, '')}</li>
						{/each}
					</ul>
					{#if detailCurriculum.source_url}
						<p>Official source: <a href={detailCurriculum.source_url}
							target="_blank" rel="noopener">{detailCurriculum.source_url}</a></p>
					{/if}
					<h3>Linked skills</h3>
					{#each detailCurriculum.skills as slug}
						<p><button class="linklike" onclick={() => goContent('skills', `/${slug}`)}>
							{contentSkills.find((x: any) => x.slug === slug)?.name ?? slug}</button></p>
					{:else}<p class="muted">No skills linked yet.</p>{/each}
					<p><button onclick={() => goContent('curriculum')}>← All entries</button></p>
				</div>
			{:else}
				<div class="panel">
					<h2>{jurisdiction} curriculum reference ({visibleCurriculum.length})</h2>
					{#if visibleCurriculum.length}
						<table>
							<thead><tr><th>Entry</th><th>Subject</th><th>Grades</th>
								<th>Strand</th><th>Code</th><th>Skills</th></tr></thead>
							<tbody>
								{#each visibleCurriculum as e}
									<tr class="clickable" onclick={() => goContent('curriculum', `/${e.id}`)}>
										<td>{e.title}
											{#if !e.source_verified}<span class="badge">unverified</span>{/if}</td>
										<td>{e.subject}</td>
										<td>{e.grade_min}–{e.grade_max}</td>
										<td>{e.strand}</td><td>{e.code || '—'}</td>
										<td>{e.skills.length}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					{:else}
						<p class="muted">No reference entries yet for {jurisdiction}.
							all 13 provinces/territories are seeded; entries land here as curricula
							are distilled further{canWriteContent ? ' — or add the first entry above' : ''}.</p>
					{/if}
				</div>
			{/if}
		{:else if contentTab === 'words'}
			{#if contentLevel === 'word-new' || contentLevel === 'word-edit'}
				<div class="panel">
					<h2>{contentLevel === 'word-new' ? 'New word' : `Edit ${detailWord}`}</h2>
					<div class="edit-form">
						<label>Word <input bind:value={newWord.word}
							disabled={contentLevel === 'word-edit'} /></label>
						<label>Level
							<select bind:value={newWord.level}>
								{#each [1,2,3,4,5,6,7,8,9,10,11,12] as g}
									<option value={g}>Level {g}</option>
								{/each}
							</select>
						</label>
						<label>Kind
							<select bind:value={newWord.kind}>
								<option value="sight">Sight word</option>
								<option value="vocab">Vocabulary</option>
							</select>
						</label>
						<label>Hint / meaning <input bind:value={newWord.hint} /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveWord}>Save word</button>
						<button onclick={() => goContent('words',
							contentLevel === 'word-edit' ? `/${encodeURIComponent(detailWord)}` : '')}>Cancel</button>
					</div>
				</div>
			{:else if contentLevel === 'word' && detailWordRow}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailWordRow.word}</h2>
						{#if canWriteContent}
							<button class="primary"
								onclick={() => goContent('words', `/${encodeURIComponent(detailWordRow.word)}/edit`)}>Edit word</button>
						{/if}
					</div>
					<table><tbody>
						<tr><th>Level</th><td>{detailWordRow.level}</td></tr>
						<tr><th>Kind</th><td>{detailWordRow.kind}</td></tr>
						<tr><th>Hint / meaning</th><td>{detailWordRow.hint || '—'}</td></tr>
						<tr><th>Source</th><td>{detailWordRow.source}</td></tr>
					</tbody></table>
					<p><button onclick={() => goContent('words')}>← All words</button></p>
				</div>
			{:else}
				<div class="panel">
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>Words ({contentWords.length})</h2>
						{#if canWriteContent}
							<button class="primary" onclick={() => goContent('words', '/new')}>New word</button>
						{/if}
					</div>
					<table>
						<thead><tr><th>Word</th><th>Level</th><th>Kind</th><th>Hint</th><th>Source</th></tr></thead>
						<tbody>
							{#each contentWords as w}
								<tr class="clickable"
									onclick={() => goContent('words', `/${encodeURIComponent(w.word)}`)}>
									<td>{w.word}</td><td>{w.level}</td><td>{w.kind}</td>
									<td>{w.hint}</td><td>{w.source}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		{:else}
			{#if contentLevel === 'template' && detailTemplate}
				<div class="panel">
					<h2>{detailTemplate.label}</h2>
					<p class="muted">{detailTemplate.description} Templates are code —
						this registry view is read-only; a new template kind is a code
						change (docs/CONTENT.md).</p>
					<table><tbody>
						<tr><th>Slug</th><td><code>{detailTemplate.id}</code></td></tr>
						<tr><th>Version</th><td>{detailTemplate.version}</td></tr>
						<tr><th>Activity type</th><td>{detailTemplate.activity}</td></tr>
						<tr><th>Generator</th><td><code>{detailTemplate.op || '—'}</code></td></tr>
						<tr><th>Subject hint</th><td>{detailTemplate.subject_hint}</td></tr>
					</tbody></table>
					<h3>Parameter schema</h3>
					{#if detailTemplate.fields.length}
						<table>
							<thead><tr><th>Field</th><th>Type</th><th>Default</th><th>Range</th><th>Help</th></tr></thead>
							<tbody>
								{#each detailTemplate.fields as f}
									<tr><td>{f.label} <code>{f.key}</code></td><td>{f.kind}</td>
										<td><code>{JSON.stringify(f.default)}</code></td>
										<td>{f.min != null ? `${f.min}–${f.max}` : '—'}</td>
										<td>{f.help}</td></tr>
								{/each}
							</tbody>
						</table>
					{:else}<p class="muted">No parameters — fixed generator.</p>{/if}
					<h3>Skills using it ({detailTemplate.skill_count})</h3>
					{#each Object.entries(detailTemplate.skills_by_version ?? {}) as [v, n]}
						<p class="muted small">v{v}: {n} skill(s){v !== detailTemplate.version ? ' — needs review' : ''}</p>
					{/each}
					{#each detailTemplate.skills as s}
						<p><button class="linklike" onclick={() => goContent('skills', `/${s.slug}`)}>
							{s.name}</button> <code>{s.slug}</code> · authored v{s.template_version}</p>
					{:else}<p class="muted">No skills yet.</p>{/each}
					{@render previewPanel('template', detailTemplate.id)}
					<p><button onclick={() => goContent('templates')}>← All templates</button></p>
				</div>
			{:else}
				<div class="panel">
					<h2>Templates ({contentTemplates.length})</h2>
					<p class="muted">Loaded template kinds, read-only. Adding a skill is
						data; adding a template is code.</p>
					<table>
						<thead><tr><th>Template</th><th>Slug</th><th>Version</th>
							<th>Activity</th><th>Parameters</th><th>Skills</th></tr></thead>
						<tbody>
							{#each contentTemplates as t}
								<tr class="clickable" onclick={() => goContent('templates', `/${t.id}`)}>
									<td>{t.label}</td><td><code>{t.id}</code></td>
									<td>{t.version}</td><td>{t.activity}</td>
									<td>{t.fields.map((f: any) => f.key).join(', ') || '—'}</td>
									<td>{t.skill_count}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		{/if}
		</div>
	</div>

{:else if view === 'settings' && adminData}
	{@render teacherCrumbs([
		{ label: adminSurface === 'board' ? '🏛️ Board admin'
			: adminSurface === 'school' ? '🏫 School admin' : '🛠️ Settings' },
		{ label: settingsTab === 'boards' ? 'School boards'
			: settingsTab === 'schools' ? (adminSurface === 'school' ? 'My school & teachers' : 'Schools')
			: settingsTab === 'classrooms' ? 'Classrooms'
			: settingsTab === 'holidays' ? 'School holidays'
			: settingsTab === 'school-years' ? 'School years'
			: settingsTab === 'database' ? 'Database backend' : 'Profiles',
		  ...(adminLevel !== 'list' ? { href: adminHash(settingsTab) } : {}) },
		...(adminLevel === 'board' || adminLevel === 'board-edit'
			|| (adminLevel === 'scope' && settingsTab === 'boards')
			? [{ label: detailBoard?.name ?? 'Board',
				...(adminLevel !== 'board' ? { href: adminHash('boards', `/${detailBoardId}`) } : {}) }]
			: []),
		...(adminLevel === 'school' || adminLevel === 'school-edit'
			|| adminLevel === 'hire'
			|| (adminLevel === 'scope' && settingsTab === 'schools')
			? [{ label: detailSchool?.name ?? 'School',
				...(adminLevel !== 'school' ? { href: adminHash('schools', `/${detailSchoolId}`) } : {}) }]
			: []),
		...(adminLevel === 'closure' || adminLevel === 'closure-edit'
			? [{ label: detailClosure?.name ?? 'Closure',
				...(adminLevel !== 'closure' ? { href: adminHash('holidays', `/${detailClosureId}`) } : {}) }]
			: []),
		...(adminLevel === 'year' || adminLevel === 'year-edit'
			? [{ label: detailYear?.label ?? 'School year',
				...(adminLevel !== 'year' ? { href: adminHash('school-years', `/${detailYearId}`) } : {}) }]
			: []),
		...(adminLevel === 'profile'
			? [{ label: detailProfile?.display_name ?? 'Profile' }] : []),
		...(adminLevel.endsWith('-edit') ? [{ label: 'Edit' }]
			: adminLevel.endsWith('-new') ? [{ label: 'New' }]
			: adminLevel === 'hire' ? [{ label: 'Hire teacher' }]
			: adminLevel === 'scope' ? [{ label: 'Admin scope' }] : [])
	])}
	<h1>{adminSurface === 'board' ? '🏛️ Board admin'
		: adminSurface === 'school' ? '🏫 School admin' : '🛠️ Settings'}</h1>
	<p class="muted">{adminSurface === 'board'
		? 'Your board(s): create and edit schools, appoint school admins, and set board holidays.'
		: adminSurface === 'school'
		? 'Your school(s): hire teachers, see classrooms, and set school holidays.'
		: `Mode: ${adminData.mode} · roles: ${adminData.roles.join(', ')}`}</p>
	{#if adminSurface === 'board' && !boards.some((b: any) => b.can_admin)}
		<p class="panel">No board scope assigned yet — a site admin assigns
			which board your board_admin grant covers in Settings → Schools.</p>
	{/if}
	{#if adminSurface === 'school' && !schools.some((x: any) => x.can_admin)}
		<p class="panel">No school scope assigned yet — a site or board admin
			assigns which school your school_admin grant covers.</p>
	{/if}
	<div class="settings-layout">
		<div class="settings-nav" role="tablist" aria-label="Admin sections">
			{#if adminSurface === 'settings'}
				<button role="tab" id="settings-tab-profiles"
					aria-selected={settingsTab === 'profiles'}
					class:active={settingsTab === 'profiles'}
					onclick={() => openSettingsTab('profiles')}>Profiles</button>
			{/if}
			{#if adminSurface !== 'school'}
				<button role="tab" id="settings-tab-boards"
					aria-selected={settingsTab === 'boards'}
					class:active={settingsTab === 'boards'}
					onclick={() => openSettingsTab('boards')}>School boards</button>
			{/if}
			<button role="tab" id="settings-tab-schools"
				aria-selected={settingsTab === 'schools'}
				class:active={settingsTab === 'schools'}
				onclick={() => openSettingsTab('schools')}>{adminSurface === 'school' ? 'My school & teachers' : 'Schools'}</button>
			{#if adminSurface === 'school'}
				<button role="tab" id="settings-tab-classrooms"
					aria-selected={settingsTab === 'classrooms'}
					class:active={settingsTab === 'classrooms'}
					onclick={() => openSettingsTab('classrooms')}>Classrooms</button>
			{/if}
			<button role="tab" id="settings-tab-holidays"
				aria-selected={settingsTab === 'holidays'}
				class:active={settingsTab === 'holidays'}
				onclick={() => openSettingsTab('holidays')}>School holidays</button>
			{#if adminSurface === 'settings'}
				<button role="tab" id="settings-tab-school-years"
					aria-selected={settingsTab === 'school-years'}
					class:active={settingsTab === 'school-years'}
					onclick={() => openSettingsTab('school-years')}>School years</button>
				<button role="tab" id="settings-tab-database"
					aria-selected={settingsTab === 'database'}
					class:active={settingsTab === 'database'}
					onclick={() => openSettingsTab('database')}>Database backend</button>
			{/if}
		</div>
		<div class="settings-content">
			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-profiles"
				hidden={settingsTab !== 'profiles'}>
				{#if adminLevel === 'profile' && detailProfile}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailProfile.display_name}</h2>
						<button class="primary" onclick={async () => { await guard(async () => {
							await post(`/api/admin/profiles/${detailProfile.id}`, { enabled: !detailProfile.enabled });
							adminData = await api('/api/admin/profiles');
						}); }}>{detailProfile.enabled ? 'Disable' : 'Enable'}</button>
					</div>
					<table><tbody>
						<tr><th>Display name</th><td>{detailProfile.display_name}</td></tr>
						<tr><th>Kind</th><td>{detailProfile.kind}</td></tr>
						<tr><th>Janus sub</th><td>{detailProfile.janus_sub}</td></tr>
						<tr><th>Enabled</th><td>{detailProfile.enabled ? 'yes' : 'no'}</td></tr>
					</tbody></table>
					<p><button onclick={() => goAdmin('profiles')}>← All profiles</button></p>
				{:else}
					<h2>Profiles</h2>
					<table>
						<thead><tr><th>Profile</th><th>Kind</th><th>Janus sub</th><th>Enabled</th></tr></thead>
						<tbody>
							{#each adminData.profiles as p}
								<tr class="clickable" onclick={() => goAdmin('profiles', `/${p.id}`)}>
									<td>{p.display_name}</td><td>{p.kind}</td><td>{p.janus_sub}</td>
									<td>{p.enabled ? 'yes' : 'no'}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			</div>

			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-boards"
				hidden={settingsTab !== 'boards'}>
				{#if adminLevel === 'board-new' || adminLevel === 'board-edit'}
					<h2>{adminLevel === 'board-new' ? 'New' : 'Edit'} school board</h2>
					<div class="edit-form">
						<label>Name <input bind:value={boardForm.name} /></label>
						<label>Slug <input bind:value={boardForm.slug} placeholder="blank = from name" /></label>
						<label class="wide">Description <textarea rows="2" bind:value={boardForm.description}></textarea></label>
						<label>City <input bind:value={boardForm.city} /></label>
						<label>Address <input bind:value={boardForm.address} /></label>
						<label>Phone <input bind:value={boardForm.phone} /></label>
						<label>Email <input bind:value={boardForm.email} /></label>
						<label>Website <input bind:value={boardForm.website} placeholder="ocdsb.ca" /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveBoard}>Save board</button>
						<button onclick={() => goAdmin('boards',
							adminLevel === 'board-edit' ? `/${detailBoardId}` : '')}>Cancel</button>
					</div>
				{:else if adminLevel === 'scope' && detailBoard}
					<h2>Board admins — {detailBoard.name}</h2>
					<p class="muted">Assign which board a board_admin grant covers.
						The Janus role grant itself is still a Janus admin step.</p>
					<div class="edit-form">
						<label>Known user
							<select bind:value={scopeForm.sub}>
								<option value="">Pick a known user…</option>
								{#each taxonomyPeople.people as p}
									<option value={p.sub}>{p.display_name || p.username} ({p.roles?.join(', ')})</option>
								{/each}
							</select>
						</label>
						<label>…or Janus username <input bind:value={scopeForm.username}
							placeholder="claimed at first login" /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={addScope}>Assign board admin</button>
						<button onclick={() => goAdmin('boards', `/${detailBoardId}`)}>Cancel</button>
					</div>
				{:else if adminLevel === 'board' && detailBoard}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailBoard.name}</h2>
						<div class="row">
							{#if detailBoard.can_admin}
								<button class="primary"
									onclick={() => goAdmin('boards', `/${detailBoardId}/edit`)}>Edit board</button>
								<button onclick={() => newSchoolForBoard(detailBoardId)}>New school</button>
							{/if}
							{#if hasRole('site_admin')}
								<button onclick={() => goAdmin('boards', `/${detailBoardId}/scope`)}>Assign board admin</button>
								<button onclick={() => deleteBoard(detailBoardId)}>Delete</button>
							{/if}
						</div>
					</div>
					<table><tbody>
						<tr><th>Name</th><td>{detailBoard.name}</td></tr>
						<tr><th>Slug</th><td><code>{detailBoard.slug || '—'}</code></td></tr>
						<tr><th>Description</th><td>{detailBoard.description || '—'}</td></tr>
						<tr><th>City</th><td>{detailBoard.city || '—'}</td></tr>
						<tr><th>Address</th><td>{detailBoard.address || '—'}</td></tr>
						<tr><th>Phone</th><td>{detailBoard.phone || '—'}</td></tr>
						<tr><th>Email</th><td>{detailBoard.email || '—'}</td></tr>
						<tr><th>Website</th><td>{#if detailBoard.website}
							<a href={detailBoard.website} target="_blank" rel="noopener">{detailBoard.website.replace(/^https?:\/\//, '')}</a>
							{:else}—{/if}</td></tr>
						<tr><th>Schools</th><td>{detailBoard.school_count}</td></tr>
					</tbody></table>
					<h3>Schools in this board</h3>
					{#if schools.filter((x: any) => x.board_id === detailBoardId).length}
						<table>
							<thead><tr><th>School</th><th>Slug</th><th>City</th><th>Classrooms</th><th>Teachers</th></tr></thead>
							<tbody>
								{#each schools.filter((x: any) => x.board_id === detailBoardId) as x}
									<tr class="clickable" onclick={() => goAdmin('schools', `/${x.id}`)}>
										<td>{x.name}</td><td><code>{x.slug || '—'}</code></td>
										<td>{x.city || '—'}</td><td>{x.classroom_count}</td><td>{x.teacher_count}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					{:else}<p class="muted">No schools in this board yet.</p>{/if}
					<h3>Board admins</h3>
					{#if taxonomyPeople.board_admins.filter((a: any) => a.board_id === detailBoardId).length}
						<table><tbody>
							{#each taxonomyPeople.board_admins.filter((a: any) => a.board_id === detailBoardId) as a}
								<tr><td>{personName(a.sub)}</td>
									<td>{#if hasRole('site_admin')}
										<button onclick={() => removeScope('board_admin', a.sub, a.board_id)}>Remove</button>
									{/if}</td></tr>
							{/each}
						</tbody></table>
					{:else}<p class="muted">No board admins assigned.</p>{/if}
					<p><button onclick={() => goAdmin('boards')}>← All school boards</button></p>
				{:else}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>School boards</h2>
						{#if hasRole('site_admin')}
							<button class="primary" onclick={() => goAdmin('boards', '/new')}>New school board</button>
						{/if}
					</div>
					<p class="muted">Board → school → classroom. Click a board for its
						details and schools.</p>
					<table>
						<thead><tr><th>Board</th><th>Slug</th><th>Schools</th><th>Contact</th></tr></thead>
						<tbody>
							{#each boards as b}
								<tr class="clickable" onclick={() => goAdmin('boards', `/${b.id}`)}>
									<td>{b.name}{#if b.description}<div class="muted">{b.description}</div>{/if}</td>
									<td><code>{b.slug || '—'}</code></td><td>{b.school_count}</td>
									<td>{#if b.email}<div>{b.email}</div>{/if}{#if b.phone}<div>{b.phone}</div>{/if}
										{#if b.website}<div>{b.website.replace(/^https?:\/\//, '')}</div>{/if}
										{#if !b.email && !b.phone && !b.website}—{/if}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			</div>

			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-schools"
				hidden={settingsTab !== 'schools'}>
				{#if adminLevel === 'school-new' || adminLevel === 'school-edit'}
					<h2>{adminLevel === 'school-new' ? 'New' : 'Edit'} school</h2>
					<div class="edit-form">
						<label>Board
							<select bind:value={schoolForm.board_id}>
								{#each boards.filter((b: any) => b.can_admin) as b}
									<option value={b.id}>{b.name}</option>
								{/each}
								{#if schoolForm.board_id && !boards.some((b: any) => b.id === schoolForm.board_id && b.can_admin)}
									<option value={schoolForm.board_id}>{boardName(schoolForm.board_id)}</option>
								{/if}
							</select>
						</label>
						<label>Name <input bind:value={schoolForm.name} /></label>
						<label>Slug <input bind:value={schoolForm.slug} placeholder="blank = from name" /></label>
						<label class="wide">Description <textarea rows="2" bind:value={schoolForm.description}></textarea></label>
						<label>City <input bind:value={schoolForm.city} /></label>
						<label>Address <input bind:value={schoolForm.address} /></label>
						<label>Phone <input bind:value={schoolForm.phone} /></label>
						<label>Email <input bind:value={schoolForm.email} /></label>
						<label>Website <input bind:value={schoolForm.website} /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveSchool}>Save school</button>
						<button onclick={() => goAdmin('schools',
							adminLevel === 'school-edit' ? `/${detailSchoolId}` : '')}>Cancel</button>
					</div>
				{:else if adminLevel === 'hire' && detailSchool}
					<h2>Hire / add a teacher — {detailSchool.name}</h2>
					<p class="muted">Pick a known user to add them now, or invite by
						Janus username/email — claiming the invite joins them to the
						school. A Janus admin must still grant the teacher role in Janus.</p>
					<SegmentedRadio name="hire-teacher-path" ariaLabel="How to add a teacher"
						bind:value={hirePath}
						options={[
							{ value: 'known', label: 'Pick existing' },
							{ value: 'username', label: 'Invite username' },
							{ value: 'email', label: 'Invite email' }
						]} />
					<div class="edit-form">
						{#if hirePath === 'known'}
							<label>Known user
								<select bind:value={hireForm.sub}>
									<option value="">Pick a known user…</option>
									{#each taxonomyPeople.people as person}
										<option value={person.sub}>{person.display_name || person.username} ({person.roles?.join(', ') || 'no roles yet'})</option>
									{/each}
								</select>
							</label>
							<label><input type="checkbox" bind:checked={hireForm.is_primary} /> Primary school</label>
						{:else}
							<label>Display name (optional)
								<input bind:value={hireForm.display_name} /></label>
							{#if hirePath === 'username'}
								<label>Janus username <input bind:value={hireForm.username} /></label>
							{:else}
								<label>Email <input type="email" bind:value={hireForm.email} /></label>
							{/if}
						{/if}
					</div>
					<div class="row">
						<button class="primary" onclick={hireTeacher}>
							{hirePath === 'known' ? 'Add teacher to school' : 'Create teacher invite link'}</button>
						<button onclick={() => goAdmin('schools', `/${detailSchoolId}`)}>Cancel</button>
					</div>
				{:else if adminLevel === 'scope' && detailSchool}
					<h2>School admins — {detailSchool.name}</h2>
					<p class="muted">Appoint a school admin for this school.
						The Janus role grant itself is still a Janus admin step.</p>
					<div class="edit-form">
						<label>Known user
							<select bind:value={scopeForm.sub}>
								<option value="">Pick a known user…</option>
								{#each taxonomyPeople.people as p}
									<option value={p.sub}>{p.display_name || p.username} ({p.roles?.join(', ')})</option>
								{/each}
							</select>
						</label>
						<label>…or Janus username <input bind:value={scopeForm.username}
							placeholder="claimed at first login" /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={addScope}>Assign school admin</button>
						<button onclick={() => goAdmin('schools', `/${detailSchoolId}`)}>Cancel</button>
					</div>
				{:else if adminLevel === 'school' && detailSchool}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailSchool.name}</h2>
						<div class="row">
							{#if detailSchool.can_admin}
								<button class="primary"
									onclick={() => goAdmin('schools', `/${detailSchoolId}/edit`)}>Edit school</button>
								<button onclick={() => goAdmin('schools', `/${detailSchoolId}/hire`)}>Hire / add a teacher</button>
								{#if hasRole('site_admin') || adminSurface === 'board'}
									<button onclick={() => goAdmin('schools', `/${detailSchoolId}/scope`)}>Assign school admin</button>
								{/if}
								<button onclick={() => deleteSchool(detailSchoolId)}>Delete</button>
							{/if}
						</div>
					</div>
					<table><tbody>
						<tr><th>Name</th><td>{detailSchool.name}</td></tr>
						<tr><th>Slug</th><td><code>{detailSchool.slug || '—'}</code></td></tr>
						<tr><th>School board</th><td>
							<button onclick={() => goAdmin('boards', `/${detailSchool.board_id}`)}>{detailSchool.board_name}</button></td></tr>
						<tr><th>Description</th><td>{detailSchool.description || '—'}</td></tr>
						<tr><th>City</th><td>{detailSchool.city || '—'}</td></tr>
						<tr><th>Address</th><td>{detailSchool.address || '—'}</td></tr>
						<tr><th>Phone</th><td>{detailSchool.phone || '—'}</td></tr>
						<tr><th>Email</th><td>{detailSchool.email || '—'}</td></tr>
						<tr><th>Website</th><td>{#if detailSchool.website}
							<a href={detailSchool.website} target="_blank" rel="noopener">{detailSchool.website.replace(/^https?:\/\//, '')}</a>
							{:else}—{/if}</td></tr>
						<tr><th>Classrooms</th><td>{detailSchool.classroom_count}</td></tr>
						<tr><th>Teachers</th><td>{detailSchool.teacher_count}</td></tr>
					</tbody></table>
					<h3>Teachers in this school</h3>
					{#if taxonomyPeople.teacher_schools.filter((m: any) => m.school_id === detailSchoolId).length}
						<table>
							<thead><tr><th>Teacher</th><th>Primary</th><th></th></tr></thead>
							<tbody>
								{#each taxonomyPeople.teacher_schools.filter((m: any) => m.school_id === detailSchoolId) as m}
									<tr><td>{personName(m.teacher_sub)}</td>
										<td>{m.is_primary ? '★' : ''}</td>
										<td>{#if detailSchool.can_admin}
											<button onclick={() => removeMembership(m.teacher_sub, m.school_id)}>Remove</button>
										{/if}</td></tr>
								{/each}
							</tbody>
						</table>
					{:else}<p class="muted">No teachers in this school yet.</p>{/if}
					<h3>School admins</h3>
					{#if taxonomyPeople.school_admins.filter((a: any) => a.school_id === detailSchoolId).length}
						<table><tbody>
							{#each taxonomyPeople.school_admins.filter((a: any) => a.school_id === detailSchoolId) as a}
								<tr><td>{personName(a.sub)}</td>
									<td>{#if hasRole('site_admin') || adminSurface === 'board'}
										<button onclick={() => removeScope('school_admin', a.sub, 0, a.school_id)}>Remove</button>
									{/if}</td></tr>
							{/each}
						</tbody></table>
					{:else}<p class="muted">No school admins assigned.</p>{/if}
					<h3>Classrooms in this school</h3>
					{#if classrooms.filter((c: any) => c.school_id === detailSchoolId).length}
						<table>
							<thead><tr><th>Classroom</th><th>Teacher</th><th>School year</th><th>Room</th><th>Students</th><th>Status</th></tr></thead>
							<tbody>
								{#each classrooms.filter((c: any) => c.school_id === detailSchoolId) as c}
									<tr class="clickable" onclick={() => openAdminClassroom(c.id)}>
										<td>{c.name}</td><td>{personName(c.teacher_sub)}</td>
										<td>{c.school_year_label || '—'}</td>
										<td>{[c.floor && `Floor ${c.floor}`, c.room_number && `Room ${c.room_number}`].filter(Boolean).join(' · ') || '—'}</td>
										<td>{c.student_count}</td>
										<td><span class="chip {c.status === 'closed' ? 'shaky' : 'solid'}">{c.status === 'closed' ? 'closed' : 'active'}</span></td>
									</tr>
								{/each}
							</tbody>
						</table>
					{:else}<p class="muted">No classrooms in this school yet.</p>{/if}
					{@render invitesPanel()}
					<p><button onclick={() => goAdmin('schools')}>← All schools</button></p>
				{:else}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{adminSurface === 'school' ? 'My school & teachers' : 'Schools'}{#if selectedBoardId} <span class="muted">· {boardName(selectedBoardId)}</span>{/if}</h2>
						{#if boards.some((b: any) => b.can_admin)}
							<button class="primary" onclick={() => newSchoolForBoard(selectedBoardId || boards.find((b: any) => b.can_admin)?.id || 0)}>New school</button>
						{/if}
					</div>
					{#if selectedBoardId}
						<p class="muted"><button onclick={() => (selectedBoardId = 0)}>← All boards</button></p>
					{/if}
					<table>
						<thead><tr><th>School</th><th>Slug</th><th>Board</th><th>City</th><th>Contact</th><th>Classrooms</th><th>Teachers</th></tr></thead>
						<tbody>
							{#each schools.filter((s: any) => !selectedBoardId || s.board_id === selectedBoardId) as s}
								<tr class="clickable" onclick={() => goAdmin('schools', `/${s.id}`)}>
									<td>{s.name}{#if s.description}<div class="muted">{s.description}</div>{/if}</td>
									<td><code>{s.slug || '—'}</code></td><td>{s.board_name}</td><td>{s.city || '—'}</td>
									<td>{#if s.email}<div>{s.email}</div>{/if}{#if s.phone}<div>{s.phone}</div>{/if}
										{#if s.website}<div>{s.website.replace(/^https?:\/\//, '')}</div>{/if}
										{#if !s.email && !s.phone && !s.website}—{/if}</td>
									<td>{s.classroom_count}</td><td>{s.teacher_count}</td>
								</tr>
							{/each}
						</tbody>
					</table>
					{@render invitesPanel()}
				{/if}
			</div>

			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-classrooms"
				hidden={settingsTab !== 'classrooms'}>
				<h2>Classrooms in your school(s)</h2>
				{#if classrooms.filter((c: any) => schools.some((x: any) => x.id === c.school_id && x.can_admin)).length === 0}
					<p class="muted">No classrooms in your school(s) yet.</p>
				{:else}
					<div class="table-scroll"><table>
						<thead><tr><th>Classroom</th><th>Teacher</th><th>School</th><th>Board</th><th>School year</th><th>Room</th><th>Students</th><th>Status</th></tr></thead>
						<tbody>
							{#each classrooms.filter((c: any) => schools.some((x: any) => x.id === c.school_id && x.can_admin)) as c}
								<tr class="clickable" onclick={() => openAdminClassroom(c.id)}>
									<td>{c.name}</td><td>{personName(c.teacher_sub)}</td>
									<td>{c.school_name || '—'}</td><td>{c.board_name || '—'}</td>
									<td>{c.school_year_label || '—'}</td>
									<td>{[c.floor && `Floor ${c.floor}`, c.room_number && `Room ${c.room_number}`].filter(Boolean).join(' · ') || '—'}</td>
									<td>{c.student_count}</td>
									<td><span class="chip {c.status === 'closed' ? 'shaky' : 'solid'}">{c.status === 'closed' ? 'closed' : 'active'}</span></td>
								</tr>
							{/each}
						</tbody>
					</table></div>
				{/if}
			</div>

			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-holidays"
				hidden={settingsTab !== 'holidays'}>
				{#if adminLevel === 'closure-new' || adminLevel === 'closure-edit'}
					<h2>{adminLevel === 'closure-new' ? 'New' : 'Edit'} closure</h2>
					<div class="edit-form">
						<label>Name <input bind:value={closureForm.name} placeholder="PA day" /></label>
						<label>Kind
							<select bind:value={closureForm.kind}>
								<option value="stat">Stat holiday</option>
								<option value="pa">PA day</option>
								<option value="seasonal">Seasonal closure</option>
								<option value="other">Other</option>
							</select>
						</label>
						<label>Starts <input type="date" bind:value={closureForm.starts_on} /></label>
						<label>Ends <input type="date" bind:value={closureForm.ends_on} /></label>
						{#if adminSurface !== 'school'}
						<label>Board{adminSurface === 'settings' ? ' (blank = province-wide)' : ''}
							<select bind:value={closureForm.board_id}>
								{#if adminSurface === 'settings'}<option value={0}>Province-wide</option>{/if}
								{#each boards.filter((b: any) => b.can_admin) as b}<option value={b.id}>{b.name}</option>{/each}
							</select>
						</label>
						{/if}
						<label>{adminSurface === 'school' ? 'School' : 'School override (optional)'}
							<select bind:value={closureForm.school_id}>
								{#if adminSurface !== 'school'}<option value={0}>Whole board / province</option>{/if}
								{#each schools.filter((x: any) => x.can_admin && (adminSurface === 'school' || !closureForm.board_id || x.board_id === closureForm.board_id)) as s}<option value={s.id}>{s.name} · {s.board_name}</option>{/each}
							</select>
						</label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveClosure}>Save closure</button>
						<button onclick={() => goAdmin('holidays',
							adminLevel === 'closure-edit' ? `/${detailClosureId}` : '')}>Cancel</button>
					</div>
				{:else if adminLevel === 'closure' && detailClosure}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailClosure.name}{#if detailClosure.seeded} <span class="chip">seeded</span>{/if}</h2>
						{#if detailClosure.can_edit}
							<div class="row">
								<button class="primary"
									onclick={() => goAdmin('holidays', `/${detailClosureId}/edit`)}>Edit closure</button>
								<button onclick={() => deleteClosure(detailClosureId)}>Delete</button>
							</div>
						{/if}
					</div>
					<table><tbody>
						<tr><th>Name</th><td>{detailClosure.name}</td></tr>
						<tr><th>Kind</th><td>{detailClosure.kind}</td></tr>
						<tr><th>Dates</th><td>{detailClosure.starts_on}{#if detailClosure.ends_on !== detailClosure.starts_on} – {detailClosure.ends_on}{/if}</td></tr>
						<tr><th>Scope</th><td>{detailClosure.school_id ? schoolName(detailClosure.school_id)
							: detailClosure.board_id ? boardName(detailClosure.board_id) : 'province-wide'}</td></tr>
						<tr><th>School year</th><td>{schoolYears.find((y: any) => y.id === closureYearId)?.label ?? '—'}</td></tr>
					</tbody></table>
					<p><button onclick={() => goAdmin('holidays')}>← All closures</button></p>
				{:else}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>School holidays</h2>
						<button class="primary" onclick={() => goAdmin('holidays', '/new')}>New closure</button>
					</div>
					<p>{@render daysLeft(calendar)}</p>
					<p class="muted">Closures by school year. Province-wide entries
						(seeded Ontario holidays, editable) apply everywhere;
						board entries cover a board (PA days); school entries
						override/add for one school. PA days are board-specific
						and are not seeded.</p>
					<div class="row">
						<label>School year
							<select bind:value={closureYearId}
								onchange={() => { closureForm.school_year_id = closureYearId; loadClosures(); }}>
								{#each schoolYears as y}<option value={y.id}>{y.label}</option>{/each}
							</select>
						</label>
					</div>
					<table>
						<thead><tr><th>Closure</th><th>Kind</th><th>Dates</th><th>Scope</th></tr></thead>
						<tbody>
							{#each closures as c}
								<tr class="clickable" onclick={() => goAdmin('holidays', `/${c.id}`)}>
									<td>{c.name}{#if c.seeded} <span class="chip">seeded</span>{/if}</td>
									<td>{c.kind}</td>
									<td>{c.starts_on}{#if c.ends_on !== c.starts_on} – {c.ends_on}{/if}</td>
									<td>{c.school_id ? schoolName(c.school_id)
										: c.board_id ? boardName(c.board_id) : 'province-wide'}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			</div>

			<div class="panel" role="tabpanel" aria-labelledby="settings-tab-school-years"
			hidden={settingsTab !== 'school-years'}>
				{#if adminLevel === 'year-new' || adminLevel === 'year-edit'}
					<h2>{adminLevel === 'year-new' ? 'New' : 'Edit'} school year</h2>
					<div class="edit-form">
						<label>Label <input bind:value={yearForm.label} placeholder="2026-2027" /></label>
						<label>Starts <input type="date" bind:value={yearForm.starts_on} /></label>
						<label>Ends <input type="date" bind:value={yearForm.ends_on} /></label>
					</div>
					<div class="row">
						<button class="primary" onclick={saveSchoolYear}>Save school year</button>
						<button onclick={() => goAdmin('school-years',
							adminLevel === 'year-edit' ? `/${detailYearId}` : '')}>Cancel</button>
					</div>
				{:else if adminLevel === 'year' && detailYear}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>{detailYear.label}</h2>
						{#if hasRole('site_admin')}
							<div class="row">
								<button class="primary"
									onclick={() => goAdmin('school-years', `/${detailYearId}/edit`)}>Edit school year</button>
								<button onclick={() => deleteSchoolYear(detailYearId)}>Delete</button>
							</div>
						{/if}
					</div>
					<table><tbody>
						<tr><th>Label</th><td>{detailYear.label}</td></tr>
						<tr><th>Starts</th><td>{detailYear.starts_on}</td></tr>
						<tr><th>Ends</th><td>{detailYear.ends_on}</td></tr>
						<tr><th>Classrooms</th><td>{detailYear.classroom_count}</td></tr>
					</tbody></table>
					<p><button onclick={() => goAdmin('school-years')}>← All school years</button></p>
				{:else}
					<div class="row" style="justify-content:space-between;align-items:center">
						<h2>School years</h2>
						{#if hasRole('site_admin')}
							<button class="primary" onclick={() => goAdmin('school-years', '/new')}>New school year</button>
						{/if}
					</div>
					<p class="muted">Site admin sets up years; every classroom
						belongs to one. Student ledgers follow the student
						across years.</p>
					<table>
						<thead><tr><th>Label</th><th>Starts</th><th>Ends</th><th>Classrooms</th></tr></thead>
						<tbody>
							{#each schoolYears as y}
								<tr class="clickable" onclick={() => goAdmin('school-years', `/${y.id}`)}>
									<td>{y.label}</td><td>{y.starts_on}</td><td>{y.ends_on}</td>
									<td>{y.classroom_count}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			</div>

		<div class="panel" role="tabpanel" aria-labelledby="settings-tab-database"
				hidden={settingsTab !== 'database'}>
				<h2>Database backend</h2>
				<p class="muted small">
					Move Basecamp's data to a different database — typically from the SQLite
					starting point to your own PostgreSQL. The wizard tests and migrates, then
					tells you what to update; Basecamp never writes <span class="mono">.env</span>
					(in Kubernetes that value is a Helm secret). Sessions do not migrate:
					everyone logs in again on the new backend. Student PINs do migrate (they
					live on profiles), so PIN login keeps working. Seed and
					<span class="mono">*-user.csv</span> overlay files are untouched, and Reload
					seed data keeps working after the switch. CLI twin:
					<span class="mono">basecamp test-db / migrate-db</span>.
				</p>
				{#if backendStatus}
					<p>
						<strong>Current backend:</strong>
						<span class="mono">{backendStatus.current.display}</span>
						{#if backendStatus.maintenance}<span class="badge">maintenance mode</span>{/if}
					</p>
				{/if}
				{#if backendError}<p class="error">{backendError}</p>{/if}
				{#if backendTestResult}
					<p class="good">Connection OK: <span class="mono">{backendTestResult.target}</span></p>
					{#if backendTestResult.tables?.length}
						<p class="muted small">Existing tables in target:
							<span class="mono">{backendTestResult.tables.join(', ')}</span></p>
					{/if}
					{#each backendTestResult.warnings ?? [] as w}
						<p class="warn small">⚠️ {w}</p>
					{/each}
				{/if}
				<form class="edit-form" onsubmit={(e) => { e.preventDefault(); backendRunMigrate(); }}>
					<label>
						Database type
						<select bind:value={backendForm.kind}>
							<option value="postgres">PostgreSQL (your own server)</option>
							<option value="sqlite">SQLite file</option>
						</select>
					</label>
					{#if backendForm.kind === 'postgres'}
						<label>Host <input bind:value={backendForm.host} autocomplete="off" /></label>
						<label>Port <input type="number" bind:value={backendForm.port} /></label>
						<label>Database name <input bind:value={backendForm.database} autocomplete="off" /></label>
						<label>
							Schema (inside the database; blank = public)
							<input bind:value={backendForm.schema} autocomplete="off" />
						</label>
						<label>Username <input bind:value={backendForm.username} autocomplete="off" /></label>
						<label>
							Password
							<input type="password" bind:value={backendForm.password} autocomplete="new-password" />
						</label>
						<div class="muted small wide">
							<p><strong>Prerequisites on the Postgres server</strong> (the wizard
							cannot do these for you):</p>
							<ul>
								<li>The database and user must already exist.</li>
								<li>Least privilege: have a Postgres admin pre-create the schema
									owned by the app user
									(<span class="mono">CREATE SCHEMA basecamp AUTHORIZATION basecamp;</span>)
									— then the app user needs only CONNECT on the database plus
									ownership of its schema, nothing more, and Basecamp only ever
									touches tables inside it, safe in a shared database like
									<span class="mono">app_dev</span>. (If the schema is missing,
									Migrate can create it only when the app user also has CREATE
									on the database; Test connect tells you which case you are in.)</li>
								<li><span class="mono">pg_hba.conf</span> must allow the app user
									from the address the container arrives from, and Postgres
									<span class="mono">listen_addresses</span> must include that
									interface.</li>
								<li>From inside Docker, <span class="mono">host.docker.internal</span>
									reaches PostgreSQL running on the host; the host firewall must
									allow the compose bridge subnet
									<span class="mono">172.23.0.0/24</span> to reach port 5432.</li>
							</ul>
						</div>
					{:else}
						<label class="wide">
							SQLite file path (inside the container / on the server)
							<input bind:value={backendForm.sqlite_path} autocomplete="off" />
						</label>
						<p class="muted small wide">Test connect may create this file empty —
							it is the file you just named. Nothing else is written until Migrate.</p>
					{/if}
					<label class="wide">
						<span>
							<input type="checkbox" bind:checked={backendWipe} />
							Wipe the target first if it is non-empty (destroys its data)
						</span>
					</label>
					{#if backendWipe}
						<label>
							Type WIPE to confirm
							<input bind:value={backendConfirm} autocomplete="off" placeholder="WIPE" />
						</label>
					{/if}
					<div class="wide row">
						<button type="button" disabled={backendBusy !== ''} onclick={backendTestConnect}>
							{backendBusy === 'test' ? 'Testing…' : 'Test connect'}
						</button>
						<button class="primary" type="submit"
							disabled={backendBusy !== '' || (backendWipe && backendConfirm.trim() !== 'WIPE')}>
							{backendBusy === 'migrate' ? 'Migrating… (writes paused)' : 'Migrate'}
						</button>
					</div>
					<p class="muted small wide">
						Migration pauses writes (maintenance mode, 503) while it copies, verifies
						row counts, and leaves the old database untouched as a fallback. A
						non-empty target is refused unless you confirm the wipe above. Target
						credentials are used for this request only — never stored, never logged.
					</p>
				</form>
				{#if backendResult}
					<h3>Database migration complete</h3>
					<p>Copied to <span class="mono">{backendResult.target}</span>:</p>
					<table>
						<thead><tr><th>Table</th><th>Rows</th></tr></thead>
						<tbody>
							{#each backendResult.counts as c (c.table)}
								<tr><td class="mono">{c.table}</td><td>{c.rows}</td></tr>
							{/each}
						</tbody>
					</table>
					<p>Please update your environment to:</p>
					<pre class="secret">{backendReveal
							? backendResult.env_assignment
							: backendResult.env_assignment_masked}</pre>
					<div class="row">
						<button type="button" onclick={() => (backendReveal = !backendReveal)}>
							{backendReveal ? 'Hide' : 'Reveal'}
						</button>
						<button type="button" onclick={backendCopyEnv}>
							{backendCopied ? 'Copied ✓' : 'Copy'}
						</button>
					</div>
					<ul class="muted small">
						{#each backendResult.warnings as w}
							<li>{w}</li>
						{/each}
					</ul>
				{/if}
			</div>
		</div>
	</div>
	{@render invitesPanel()}
{/if}

<style>
	.view-switcher { margin-bottom: 1rem; }
	.breadcrumbs {
		display: flex; flex-wrap: wrap; gap: 0.45rem; align-items: center;
		margin-bottom: 0.75rem; color: var(--muted);
	}
	.breadcrumbs a { color: var(--muted); }
	.breadcrumbs a:hover { color: var(--accent); }
	.breadcrumbs [aria-current='page'] { color: var(--text); font-weight: 600; }
	.crumb-sep { color: var(--border); }
	.invite-banner { border-color: var(--accent); margin-bottom: 1rem; }
	.invite-link {
		border: 1px solid var(--accent); border-radius: 10px;
		padding: 0.8rem 1rem; margin-bottom: 1rem; background: var(--panel-2);
	}
	.invite-link input { flex: 1 1 320px; font-family: var(--mono); font-size: 0.9rem; }
	/* Header "Log in" menu scrolls here; clear the sticky header. */
	.login-panel { scroll-margin-top: 4.5rem; }
	.login-panel:focus { outline: 2px solid var(--accent); outline-offset: 2px; }
	.player { max-width: 760px; margin: 0 auto; }
	/* Pick anything: student-friendly big rows, not card piles. */
	.pick-table td, .pick-table th { padding: 0.85rem 0.7rem; font-size: 1.05rem; }
	.pick-table tbody tr:hover { background: var(--panel-2); }
	.prompt { font-size: 1.7rem; font-weight: 650; white-space: pre-wrap; margin: 1.2rem 0; }
	.prompt.mono { font-family: ui-monospace, monospace; letter-spacing: 0.08em; line-height: 1.35; }
	.choices { display: grid; grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); gap: 0.7rem; }
	.entry { font-size: 1.5rem; width: 12rem; text-align: center; }
	.progress { height: 8px; background: var(--panel-2); border-radius: 99px; overflow: hidden; }
	.progress div { height: 100%; background: var(--accent); transition: width .3s; }
	.feedback { margin-top: 1.2rem; padding: 1rem; border: 1px solid var(--border); border-radius: 12px; }
	.feedback.good { border-color: var(--good); }
	.line { width: 100%; height: 3rem; accent-color: var(--accent); }
	.line-value { font-size: 2.2rem; font-weight: 800; text-align: center; margin: 0.4rem; }
	.figure { width: min(340px, 100%); height: auto; display: block; margin: 0 auto 1rem; }
	.fig-shape { fill: #2a4a6a; stroke: #9fd0ff; stroke-width: 4; }
	.die { fill: #f4f1e8; stroke: #9fd0ff; stroke-width: 4; }
	.pip { fill: #1c2430; }
	.fig-line { stroke: #9fd0ff; stroke-width: 5; stroke-linecap: round; }
	.fig-label { fill: var(--text); font-size: 22px; }
	.grid-line { stroke: #3a5a4a; stroke-width: 2; }
	.canada-map { width: 100%; height: auto; background: #10222e; border-radius: 12px; margin-bottom: 1rem; cursor: pointer; }
	.map-region { fill: #2a4a3a; stroke: #9fd8b4; stroke-width: 3; transition: fill .25s; }
	.map-region:hover { fill: #3a6a4f; }
	.map-lake { fill: #10222e; stroke: #5aa0be; stroke-width: 2; }
	.map-grid-line { stroke: #7fb6d9; stroke-width: 1.5; stroke-dasharray: 7 6; opacity: .65; }
	.map-grid-label { fill: #bfe3f5; font-size: 19px; font-weight: 600; }
	.map-pin-dot { fill: var(--accent); stroke: #fff; stroke-width: 3; }
	.match { display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; margin-bottom: 1rem; }
	.sort-cols { display: grid; gap: 0.8rem; margin-bottom: 1rem; }
	.sort-col { border: 2px dashed var(--border); border-radius: 12px; padding: 0.7rem;
		min-height: 9rem; display: grid; align-content: start; gap: 0.5rem; }
	.sort-col h3 { margin: 0 0 0.3rem; text-align: center; }
	.match div { display: grid; gap: 0.6rem; align-content: start; }
	.match button.paired { border-color: var(--good); }
	.coins { font-size: 1.4rem; font-weight: 750; color: var(--accent); }
	label { display: grid; gap: 0.3rem; margin: 0.5rem 0; }
	/* Settings: left-tab panel, fleet style (Janus profile shape). */
	.settings-layout {
		display: grid; grid-template-columns: 200px minmax(0, 1fr);
		gap: 1.25rem; align-items: start;
	}
	.settings-nav {
		display: flex; flex-direction: column; gap: 0.35rem;
		position: sticky; top: 1rem;
	}
	.settings-nav button { text-align: left; }
	.settings-nav button.active {
		background: var(--accent-dark); border-color: var(--accent);
		color: #fde68a; font-weight: 600;
	}
	.settings-content { min-width: 0; }
	.settings-content [hidden] { display: none; }
	@media (max-width: 820px) {
		.settings-layout { grid-template-columns: minmax(0, 1fr); }
		.settings-nav { flex-direction: row; overflow-x: auto; position: static; }
		.settings-nav button { white-space: nowrap; }
	}
	.small { font-size: 0.88rem; }
	.mono { font-family: var(--mono); font-size: 0.92em; word-break: break-all; }
	.linklike { background: none; border: none; color: var(--accent, #f0a840); cursor: pointer; padding: 0; font: inherit; }
	.preview-list li { margin-bottom: 1rem; }
	.badge {
		border: 1px solid #92400e; color: #fbbf24; border-radius: 999px;
		padding: 0.1rem 0.55rem; font-size: 0.82rem; margin-left: 0.5rem;
	}
	.warn { color: #fbbf24; }
	.edit-form {
		display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
		gap: 0.8rem; margin-bottom: 1rem;
	}
	.edit-form label {
		display: flex; flex-direction: column; gap: 0.3rem;
		font-size: 0.92rem; color: var(--muted);
	}
	.edit-form .wide { grid-column: 1 / -1; }
	/* Add-person forms: common details first, then a ruled
	   division, then how they join (mode + its variable field). */
	.form-section { margin: 0.9rem 0 0.4rem; font-size: 1rem; }
	.form-divider {
		border-top: 1px solid var(--border);
		padding-top: 0.9rem; margin-top: 1.1rem;
	}
	.secret {
		white-space: pre-wrap; word-break: break-all;
		border: 1px solid var(--border); border-radius: 8px;
		padding: 0.6rem 0.8rem; background: var(--panel-2);
		font-family: var(--mono); font-size: 0.9rem;
	}

	.typing-target { font-family: 'Courier Prime', 'Special Elite', 'American Typewriter',
		ui-monospace, 'Courier New', monospace; font-size: 2rem; letter-spacing: 0.06em;
		line-height: 1.5; padding: 1rem; border: 1px solid var(--border);
		border-radius: 12px; cursor: text; outline: none; word-break: break-word; }
	.typing-target:focus { border-color: var(--accent); }
	.type-cell { display: inline-flex; flex-direction: column; align-items: center;
		min-width: 0.72em; }
	.type-char { opacity: 0.45; }
	.type-cell.done .type-char { opacity: 1; color: var(--good, #7fb069); font-weight: 700; }
	.type-cell.missed .type-char { opacity: 1; color: #e4572e; font-weight: 700; }
	.type-cell.current .type-char { opacity: 0.9; }
	.type-blank { width: 0.85em; height: 0.14em; border-radius: 2px;
		background: var(--muted); opacity: 0.55; }
	.type-cell.done .type-blank { background: var(--good, #7fb069); opacity: 1; }
	.type-cell.missed .type-blank, .type-cell.wrong .type-blank { background: #e4572e; opacity: 1; }
	.type-cell.wrong { background: rgba(228, 87, 46, 0.25); border-radius: 6px; }
	.type-cell.current .type-blank { background: var(--accent); opacity: 1; }
	.type-good { color: var(--good, #7fb069); font-weight: 700; }
	.type-bad { color: #e4572e; font-weight: 700; }
	.type-keyboard { margin-top: 0.8rem; display: grid; gap: 0.35rem; justify-items: center; }
	.type-krow { display: flex; gap: 0.35rem; }
	.type-key { min-width: 2.4rem; padding: 0.55rem 0; font-family: ui-monospace, monospace;
		text-transform: uppercase; }
	.type-key.home { border-bottom: 3px solid var(--muted); }
	.type-key.next { background: var(--accent); color: #1a1207; font-weight: 800; }
	.type-key.space-key { min-width: 16rem; text-transform: none; }
	.preview-typing { font-size: 1.4rem; }
	@media (prefers-reduced-motion: reduce) {
		.type-cell.wrong { transition: none; }
	}

	.fake-email { border: 1px solid var(--border, #444); border-radius: 12px;
		padding: 1rem 1.1rem; margin: 0.8rem 0; text-align: left;
		background: rgba(255,255,255,0.03); }
	.fake-email-head { display: flex; justify-content: space-between; gap: 1rem;
		border-bottom: 1px solid var(--border, #444); padding-bottom: 0.5rem; }
	.fake-email-from { margin: 0.7rem 0 0.2rem; }
	.fake-email-subject { font-weight: 700; font-size: 1.1rem; margin: 0.2rem 0; }
	.fake-email-body { white-space: pre-wrap; }
	.fake-link { color: #7cc4ff; text-decoration: underline dotted; cursor: not-allowed; }
	.reply-box { display: grid; gap: 0.6rem; text-align: left; }
	.reply-box textarea { width: 100%; }

	/* Backpack pack cards: tap to pack/unpack, amber = packed. */
	.pack-grid { display: grid; gap: 0.6rem; margin-bottom: 0.8rem;
		grid-template-columns: repeat(auto-fill, minmax(190px, 1fr)); }
	.pack-card { position: relative; display: grid; gap: 0.15rem;
		text-align: left; align-content: start; padding: 0.7rem 0.8rem 0.7rem 2.4rem;
		border-radius: 12px; min-height: 64px; }
	.pack-card .pack-check { position: absolute; left: 0.7rem; top: 0.7rem;
		width: 1.15rem; height: 1.15rem; border-radius: 5px;
		border: 2px solid var(--muted); display: grid; place-items: center;
		font-size: 0.85rem; font-weight: 800; line-height: 1; color: #451a03; }
	.pack-card.packed { background: var(--accent-dark); border-color: var(--accent); }
	.pack-card.packed .pack-check { background: var(--accent); border-color: var(--accent); }
	.pack-name { font-weight: 650; }
	.pack-meta { color: var(--muted); font-size: 0.85rem; }
	.pack-card.packed .pack-meta { color: #fde68a; }
	.pack-jar { font-size: 0.85rem; color: var(--good); }
	.pack-jarbar { height: 6px; border-radius: 99px; background: var(--panel);
		overflow: hidden; margin-top: 0.25rem; }
	.pack-jarbar span { display: block; height: 100%; background: var(--good); }
</style>
