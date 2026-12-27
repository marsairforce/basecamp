<script lang="ts">
	// Segmented radio control for the add-person mode selectors. Native
	// radio inputs (visually hidden, labels are the segments) so arrow-key
	// navigation, focus, and screen-reader semantics come from the
	// platform instead of being reimplemented. Equal-width segments in one
	// row; four options fold to a tidy 2×2 on narrow screens rather than
	// wrapping raggedly like the old button row did.
	let {
		value = $bindable(''),
		options,
		name,
		ariaLabel
	}: {
		value?: string;
		options: { value: string; label: string }[];
		name: string;
		ariaLabel: string;
	} = $props();
</script>

<div class="segmented count-{options.length}" role="radiogroup" aria-label={ariaLabel}>
	{#each options as o (o.value)}
		<label class:selected={value === o.value}>
			<input type="radio" {name} value={o.value} bind:group={value} />
			<span>{o.label}</span>
		</label>
	{/each}
</div>

<style>
	.segmented {
		display: grid;
		gap: 0;
		margin: 0.5rem 0 1rem;
		border: 1px solid var(--border, #334155);
		border-radius: 10px;
		overflow: hidden;
	}
	.count-3 { grid-template-columns: repeat(3, 1fr); }
	.count-4 { grid-template-columns: repeat(4, 1fr); }
	label {
		position: relative;
		display: flex;
		align-items: center;
		justify-content: center;
		text-align: center;
		padding: 0.55rem 0.5rem;
		cursor: pointer;
		background: var(--panel, #111827);
		color: var(--text, #e5e7eb);
		border-left: 1px solid var(--border, #334155);
		line-height: 1.25;
	}
	label:first-child { border-left: none; }
	label:hover { border-color: var(--accent); }
	label.selected {
		background: var(--accent-dark);
		color: #fde68a;
		font-weight: 650;
		box-shadow: inset 0 0 0 1px var(--accent);
	}
	/* Keep the input focusable for keyboard/AT; the label is the visual. */
	input {
		position: absolute;
		opacity: 0;
		inset: 0;
		width: auto; height: auto; min-height: 0;
		margin: 0;
		cursor: pointer;
	}
	label:focus-within {
		outline: 2px solid var(--accent);
		outline-offset: -2px;
		z-index: 1;
	}
	@media (max-width: 640px) {
		.count-4 { grid-template-columns: repeat(2, 1fr); }
		.count-4 label:nth-child(3) { border-left: none; }
		.count-4 label:nth-child(n + 3) { border-top: 1px solid var(--border, #334155); }
		label { padding: 0.5rem 0.35rem; font-size: 0.95rem; }
	}
</style>
