<script lang="ts">
	import { flushSync } from 'svelte';
	import TextAvatarPicker from './TextAvatarPicker.svelte';
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { mdiClose, mdiCamera, mdiImage } from '@mdi/js';
	import { m } from '$lib/paraglide/messages.js';
	import { Button, Link, Navbar, Preloader } from 'konsta/svelte';
	import { fileToAvatar } from '$lib/utils/image';
	import { capturePhoto, pickMedia } from '$lib/utils/media';
	import { isMobile, isIos } from '$lib/utils/environment';
	import Avatar from './Avatar.svelte';

	let {
		avatar = $bindable(),
		loading = false,
		onSelect,
		onClose,
		onSave,
		saveLabel,
		saveDisabled = false,
	}: {
		avatar?: string | undefined;
		loading?: boolean;
		onSelect?: () => void;
		onClose?: () => void;
		onSave?: () => void;
		saveLabel?: string;
		saveDisabled?: boolean;
	} = $props();

	let view = $state<'picker' | 'text'>('picker');
	const defaultAvatars = [
		'🐸',
		'🐱',
		'🐶',
		'🦊',
		'🐻',
		'🐼',
		'🦁',
		'🐷',
		'🐧',
		'🦉',
		'🐢',
		'🦄',
		'👻',
		'🐰',
		'🐮',
		'🐵',
	];

	async function setAvatar(file: File | null | undefined) {
		if (!file) return;
		avatar = await fileToAvatar(file);
		onSelect?.();
	}

	function removeAvatar() {
		avatar = undefined;
	}

	function selectDefaultAvatar(emoji: string) {
		const canvas = document.createElement('canvas');
		canvas.width = 256;
		canvas.height = 256;
		const ctx = canvas.getContext('2d')!;

		ctx.fillStyle = '#e5e7eb';
		ctx.beginPath();
		ctx.arc(128, 128, 128, 0, Math.PI * 2);
		ctx.fill();

		ctx.font =
			'140px "Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", sans-serif';
		ctx.textAlign = 'center';
		ctx.textBaseline = 'middle';
		ctx.fillText(emoji, 128, 128);

		avatar = canvas.toDataURL('image/png');
		onSelect?.();
	}

	let focusTextAvatarInput: (() => void) | undefined = $state();

	function openTextEditor() {
		// flushSync mounts TextAvatarPicker synchronously inside this click
		// handler, so iOS still considers us in user-gesture context when we
		// call focus — that's the only way the soft keyboard opens on a
		// programmatic focus on iOS WKWebView.
		flushSync(() => {
			view = 'text';
		});
		focusTextAvatarInput?.();
	}
</script>

<div class="column h-full">
	<div class="flex-1 overflow-y-auto">
		{#if loading}
			<div
				class="column"
				style="height: 100%; align-items: center; justify-content: center"
			>
				<Preloader />
			</div>
		{:else if view === 'picker'}
			{#if onClose || (onSave && isIos)}
				<Navbar
					transparent
					rightClass={saveDisabled ? 'ios-right-disabled' : ''}
				>
					{#snippet left()}
						{#if onClose}
							<Link iconOnly onClick={onClose} data-testid="edit-photo-close">
								<wa-icon src={wrapPathInSvg(mdiClose)} style="font-size: 24px"
								></wa-icon>
							</Link>
						{/if}
					{/snippet}
					{#snippet right()}
						{#if isIos && onSave}
							<Link onClick={onSave} data-testid="edit-photo-save-btn">
								{saveLabel || m.save()}
							</Link>
						{/if}
					{/snippet}
				</Navbar>
			{/if}

			<!-- Avatar preview with remove button -->
			<div class="column" style="align-items: center; padding: 16px 0 24px;">
				<div
					style="position: relative; display: inline-block;"
					data-testid="avatar-preview"
				>
					<Avatar size={140} image={avatar} />
					{#if avatar}
						<button
							class="absolute top-2 end-2 w-10 h-10 rounded-[10px] bg-white text-gray-700 border-none cursor-pointer flex items-center justify-center transition-colors duration-200 hover:bg-gray-100 dark:bg-gray-600 dark:text-white dark:hover:bg-gray-500"
							onclick={removeAvatar}
							aria-label={m.removePhoto()}
						>
							<wa-icon src={wrapPathInSvg(mdiClose)} style="font-size: 20px"
							></wa-icon>
						</button>
					{/if}
				</div>
			</div>

			<!-- Action buttons: Camera, Photo, Text -->
			<div
				class="row gap-4"
				style="justify-content: center; padding: 0 16px 24px;"
			>
				{#if isMobile}
					<div class="column" style="align-items: center; gap: 8px;">
						<Button
							tonal
							onClick={async () => setAvatar(await capturePhoto('user'))}
							class="icon-only"
							data-testid="edit-photo-camera"
						>
							<wa-icon src={wrapPathInSvg(mdiCamera)} style="font-size: 28px"
							></wa-icon>
						</Button>
						<span class="text-sm" style="color: var(--k-text-color)"
							>{m.camera()}</span
						>
					</div>
				{/if}

				<div class="column" style="align-items: center; gap: 8px;">
					<Button
						tonal
						onClick={async () =>
							setAvatar((await pickMedia('image', false))?.[0])}
						class="icon-only"
						data-testid="edit-photo-gallery"
					>
						<wa-icon src={wrapPathInSvg(mdiImage)} style="font-size: 28px"
						></wa-icon>
					</Button>
					<span class="text-sm" style="color: var(--k-text-color)"
						>{m.photo()}</span
					>
				</div>

				<div class="column" style="align-items: center; gap: 8px;">
					<Button
						tonal
						data-testid="edit-photo-text"
						onClick={openTextEditor}
						class="icon-only"
						style="font-size: 20px; font-weight: 600"
					>
						Aa
					</Button>
					<span class="text-sm" style="color: var(--k-text-color)"
						>{m.text()}</span
					>
				</div>
			</div>

			<!-- Divider -->
			<div style="height: 1px; background: var(--k-hairline-color);"></div>

			<!-- Default avatars grid -->
			<div class="grid grid-cols-4 gap-3 pt-6 px-4 justify-items-center">
				{#each defaultAvatars as emoji}
					<button
						class="w-[72px] h-[72px] rounded-full bg-gray-200 border-none cursor-pointer flex items-center justify-center transition-all duration-200 hover:scale-105 hover:bg-gray-300 active:scale-95"
						onclick={() => selectDefaultAvatar(emoji)}
					>
						<span style="font-size: 32px">{emoji}</span>
					</button>
				{/each}
			</div>
		{:else}
			<TextAvatarPicker
				existingAvatar={avatar}
				bind:focusInput={focusTextAvatarInput}
				onSelect={nextAvatar => {
					avatar = nextAvatar;
					view = 'picker';
				}}
				onClose={() => (view = 'picker')}
			/>
		{/if}
	</div>

	{#if view === 'picker' && !loading && onSave && !isIos}
		<div class="flex justify-end p-4">
			<Button
				rounded
				inline
				tonal
				disabled={saveDisabled}
				onClick={onSave}
				data-testid="edit-photo-save-btn"
			>
				{saveLabel || m.save()}
			</Button>
		</div>
	{/if}
</div>
