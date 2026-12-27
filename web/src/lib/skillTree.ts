// Prerequisite ordering for the Content skills table.
//
// Flat default: topological order, so a skill always appears
// after its prerequisites. Ties break by subject, grade, name.
// Cycle-safe: skills trapped in a prerequisite cycle (should be
// impossible — the server refuses to create one) are appended
// in tie-break order instead of vanishing.
//
// Tree view: dependents fold under their PRIMARY prerequisite
// (the first listed). A skill with several prerequisites
// appears once, under the primary; its other prerequisites are
// still shown in its table row / detail. One home per skill
// keeps the tree a tree.

export type SkillLike = {
	slug: string;
	name: string;
	subject: string;
	grade: number;
	prereqs: string[];
};

function tieBreak(a: SkillLike, b: SkillLike): number {
	return a.subject.localeCompare(b.subject)
		|| a.grade - b.grade
		|| a.name.localeCompare(b.name);
}

export function topoOrder<T extends SkillLike>(skills: T[]): T[] {
	const bySlug = new Map(skills.map((s) => [s.slug, s]));
	const placed = new Set<string>();
	const out: T[] = [];
	let remaining = [...skills].sort(tieBreak);
	while (remaining.length) {
		const ready = remaining.filter((s) =>
			s.prereqs.every((p) => !bySlug.has(p) || placed.has(p)));
		if (!ready.length) {
			// Cycle: append the rest rather than lose them.
			out.push(...remaining);
			break;
		}
		for (const s of ready) {
			placed.add(s.slug);
			out.push(s);
		}
		remaining = remaining.filter((s) => !placed.has(s.slug));
	}
	return out;
}

export type TreeRow<T> = { skill: T; depth: number; hasChildren: boolean };

export function treeRows<T extends SkillLike>(
	skills: T[], collapsed: Set<string>): TreeRow<T>[] {
	const bySlug = new Map(skills.map((s) => [s.slug, s]));
	const children = new Map<string, T[]>();
	const roots: T[] = [];
	for (const s of topoOrder(skills)) {
		const primary = s.prereqs.find((p) => bySlug.has(p));
		if (primary && primary !== s.slug) {
			const list = children.get(primary) ?? [];
			list.push(s);
			children.set(primary, list);
		} else {
			roots.push(s);
		}
	}
	const rows: TreeRow<T>[] = [];
	const seen = new Set<string>();
	const walk = (s: T, depth: number) => {
		if (seen.has(s.slug)) return; // cycle guard
		seen.add(s.slug);
		const kids = (children.get(s.slug) ?? []).sort(tieBreak);
		rows.push({ skill: s, depth, hasChildren: kids.length > 0 });
		if (!collapsed.has(s.slug)) {
			for (const k of kids) walk(k, depth + 1);
		} else {
			// Folded away: mark descendants seen so the
			// unreachable-leftover pass does not resurrect them.
			const hide = (x: T) => {
				if (seen.has(x.slug)) return;
				seen.add(x.slug);
				for (const k of children.get(x.slug) ?? []) hide(k);
			};
			for (const k of kids) hide(k);
		}
	};
	for (const r of roots.sort(tieBreak)) walk(r, 0);
	// Anything unreachable (cycle members) still shows, as roots.
	for (const s of topoOrder(skills)) {
		if (!seen.has(s.slug)) walk(s, 0);
	}
	return rows;
}

export function allParentSlugs(skills: SkillLike[]): string[] {
	const slugs = new Set(skills.map((s) => s.slug));
	return skills
		.filter((s) => skills.some((x) => x.prereqs.find((p) => slugs.has(p)) === s.slug))
		.map((s) => s.slug);
}
