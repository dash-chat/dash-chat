<script lang="ts">
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { mdiAccountGroupOutline } from '@mdi/js';
	import { m } from '$lib/paraglide/messages.js';

	import {
		createMutation,
		createQuery,
		useQueryClient,
	} from '@tanstack/svelte-query';
	import { groupChatQueries, setGroupInfoMutation } from 'dash-chat-queries';
	import { goto } from '$app/navigation';
	import { Page, Navbar, NavbarBackLink, Link } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { isIos } from '$lib/utils/environment';
	import { page } from '$app/state';
	import { showToast } from '$lib/utils/toasts';
	import FormInput from '$lib/components/form/FormInput.svelte';
	import Form from '$lib/components/form/Form.svelte';
	import Container from '$lib/components/layout_helpers/Container.svelte';
	import EditableAvatar from '$lib/components/profiles/EditableAvatar.svelte';
	import EditingPhotoPage from './EditingPhotoPage.svelte';

	let chatId = page.params.chatId!;

	const queryClient = useQueryClient();
	const info = createQuery(() => groupChatQueries.info(chatId));
	const setInfo = createMutation(() => setGroupInfoMutation(queryClient));

	let image = $state<string | undefined>(undefined);
	let name = $state<string>('');
	let description = $state<string>('');

	let initialized = false;

	$effect(() => {
		const i = info.data;
		if (i !== undefined && !initialized) {
			initialized = true;
			image = i.image ?? undefined;
			name = i.name || '';
			description = i.description || '';
		}
	});

	const saveDisabled = $derived(name.trim() === '');

	let editingPhoto = $state(false);
	let imageBeforeEdit = $state<string | undefined>(undefined);

	function startEditPhoto() {
		imageBeforeEdit = image;
		editingPhoto = true;
	}

	function cancelEditPhoto() {
		image = imageBeforeEdit;
		editingPhoto = false;
	}

	function confirmEditPhoto() {
		editingPhoto = false;
	}

	async function save() {
		if (saveDisabled) return;
		try {
			await setInfo.mutateAsync({
				chatId,
				info: {
					name: name.trim(),
					description: description.trim() || null,
					image: image ?? null,
				},
			});
			goto(`/group-chat/${chatId}/info`);
		} catch (e) {
			console.error(e);
			showToast(m.errorUnexpected(), 'unexpected', e);
		}
	}
</script>

{#if editingPhoto}
	<EditingPhotoPage
		bind:avatar={image}
		onConfirm={confirmEditPhoto}
		onCancel={cancelEditPhoto}
	/>
{:else}
	<Page>
		<Navbar
			title={m.editGroup()}
			titleClass="opacity1"
			transparent={true}
			rightClass={saveDisabled ? 'ios-right-disabled' : ''}
		>
			{#snippet left()}
				<NavbarBackLink onClick={() => goto(`/group-chat/${chatId}/info`)} />
			{/snippet}
			{#snippet right()}
				{#if isIos}
					<Link data-testid="group-info-edit-save-btn" onClick={save}>
						{m.save()}
					</Link>
				{/if}
			{/snippet}
		</Navbar>

		{#if info.isSuccess}
			<Container class="pt-2">
				<EditableAvatar
					{image}
					fallbackIcon={mdiAccountGroupOutline}
					onEdit={startEditPhoto}
				/>

				<Form>
					<FormInput
						data-testid="group-info-edit-name"
						type="text"
						bind:value={name}
						label={m.name()}
					/>

					<FormInput
						data-testid="group-info-edit-description"
						type="textarea"
						inputStyle={{ 'min-height': '2em' }}
						bind:value={description}
						label={m.description()}
					/>
				</Form>
			</Container>

			{#if !isIos}
				<FixedActionButton
					testId="group-info-edit-save-btn"
					onClick={save}
					disabled={saveDisabled}
				>
					{m.save()}
				</FixedActionButton>
			{/if}
		{/if}
	</Page>
{/if}
