<script lang="ts">
	// Avatar combobox: the text field stays (any emoji can be typed or
	// pasted), and the ▾ button opens a picker grid of curated choices.
	// Stored format is unchanged — just the emoji string.
	let { value = $bindable('🦊'), label = 'Avatar emoji' }: { value?: string; label?: string } =
		$props();

	let open = $state(false);
	let root = $state<HTMLElement | null>(null);
	let toggleBtn = $state<HTMLButtonElement | null>(null);

	const groups: { name: string; options: [string, string][] }[] = [
		{
			name: 'Animals',
			options: [
				['🦊', 'Fox'], ['🐮', 'Cow'], ['🐑', 'Sheep'], ['🐴', 'Horse'],
				['🦒', 'Giraffe'], ['🦉', 'Owl'], ['🐼', 'Panda'], ['🐸', 'Frog'],
				['🐢', 'Turtle'], ['🐧', 'Penguin'], ['🐱', 'Cat'], ['🐶', 'Dog'],
				['🐰', 'Rabbit'], ['🐻', 'Bear'], ['🦁', 'Lion'], ['🐘', 'Elephant'],
				['🐵', 'Monkey'], ['🐷', 'Pig'], ['🐔', 'Chicken'], ['🦄', 'Unicorn'],
				['🐲', 'Dragon'], ['🦓', 'Zebra'], ['🦘', 'Kangaroo'], ['🦥', 'Sloth'],
				['🦦', 'Otter'], ['🦔', 'Hedgehog'], ['🐙', 'Octopus'], ['🦋', 'Butterfly'],
				['🐝', 'Bee'], ['🐞', 'Ladybug'], ['🦖', 'Dinosaur'], ['🐳', 'Whale']
			]
		},
		{
			name: 'People',
			options: [
				['👦', 'Boy'], ['👦🏻', 'Boy, light skin'], ['👦🏽', 'Boy, medium skin'], ['👦🏿', 'Boy, dark skin'],
				['👧', 'Girl'], ['👧🏻', 'Girl, light skin'], ['👧🏽', 'Girl, medium skin'], ['👧🏿', 'Girl, dark skin'],
				['🧒', 'Child'], ['🧒🏻', 'Child, light skin'], ['🧒🏽', 'Child, medium skin'], ['🧒🏿', 'Child, dark skin'],
				['👩‍🚀', 'Astronaut'], ['🦸', 'Superhero'], ['🧙', 'Wizard'], ['🧑‍🎨', 'Artist']
			]
		},
		{
			name: 'Fun',
			options: [
				['⭐', 'Star'], ['🚀', 'Rocket'], ['🌈', 'Rainbow'], ['🔥', 'Campfire'],
				['🏕️', 'Tent'], ['🎸', 'Guitar'], ['⚽', 'Soccer ball'], ['🏀', 'Basketball'],
				['🎨', 'Palette'], ['📚', 'Books'], ['🧩', 'Puzzle piece'], ['🎈', 'Balloon'],
				['🍎', 'Apple'], ['🍓', 'Strawberry'], ['🌻', 'Sunflower'], ['🌙', 'Moon']
			]
		}
	];

	function pick(emoji: string) {
		value = emoji;
		open = false;
		toggleBtn?.focus();
	}

	function onWindowClick(e: MouseEvent) {
		if (open && root && !root.contains(e.target as Node)) open = false;
	}

	function onKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape' && open) {
			open = false;
			toggleBtn?.focus();
		}
	}
</script>

<svelte:window onclick={onWindowClick} onkeydown={onKeydown} />

<span class="avatar-picker" bind:this={root}>
	<input aria-label={label} placeholder="Avatar emoji" bind:value />
	<button
		type="button"
		class="toggle"
		bind:this={toggleBtn}
		aria-haspopup="listbox"
		aria-expanded={open}
		aria-label="Pick an avatar"
		title="Pick an avatar"
		onclick={() => (open = !open)}>▾</button>
	{#if open}
		<span class="popover" role="listbox" aria-label="Avatar choices">
			{#each groups as g}
				<span class="group-name">{g.name}</span>
				<span class="grid">
					{#each g.options as [emoji, name]}
						<button
							type="button"
							role="option"
							aria-selected={value === emoji}
							aria-label={name}
							title={name}
							class:selected={value === emoji}
							onclick={() => pick(emoji)}>{emoji}</button>
					{/each}
				</span>
			{/each}
			<span class="hint">…or type any emoji in the field.</span>
		</span>
	{/if}
</span>

<style>
	.avatar-picker {
		position: relative;
		display: inline-flex;
		gap: 0.25rem;
		vertical-align: middle;
	}
	.avatar-picker input {
		width: 4.5rem;
		text-align: center;
		font-size: 1.1rem;
	}
	.toggle {
		padding: 0.2rem 0.5rem;
	}
	.popover {
		position: absolute;
		top: calc(100% + 0.35rem);
		left: 0;
		z-index: 40;
		display: block;
		width: 17rem;
		max-width: 90vw;
		padding: 0.6rem;
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: 10px;
		box-shadow: 0 10px 30px rgba(0, 0, 0, 0.45);
	}
	.group-name {
		display: block;
		color: var(--muted);
		font-size: 0.78rem;
		font-weight: 600;
		margin: 0.35rem 0 0.25rem;
	}
	.group-name:first-child {
		margin-top: 0;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(8, 1fr);
		gap: 0.15rem;
	}
	.grid button {
		font-size: 1.25rem;
		line-height: 1.5;
		padding: 0.1rem;
		background: transparent;
		border: 1px solid transparent;
		border-radius: 8px;
	}
	.grid button:hover,
	.grid button:focus-visible {
		border-color: var(--accent);
		background: var(--panel-2);
	}
	.grid button.selected {
		border-color: var(--accent);
		background: var(--accent-dark);
	}
	.hint {
		display: block;
		color: var(--muted);
		font-size: 0.78rem;
		margin-top: 0.45rem;
	}
</style>
