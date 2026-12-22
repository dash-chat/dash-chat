<script lang="ts">
	import { getContext } from 'svelte';
	import { goto } from '$app/navigation';
	import type {
		ChatsStore,
		ContactsStore,
		VerifyingKey,
	} from 'dash-chat-stores';
	import { createMutation, useQueryClient } from '@tanstack/svelte-query';
	import { setGroupInfoMutation } from 'dash-chat-queries';
	import { useReactiveValue } from '$lib/stores/use-signal';
	import MembersStep from './MembersStep.svelte';
	import GroupInfoStep from './GroupInfoStep.svelte';

	const chatsStore: ChatsStore = getContext('chats-store');
	const contactsStore: ContactsStore = getContext('contacts-store');
	const queryClient = useQueryClient();
	const setInfo = createMutation(() => setGroupInfoMutation(queryClient));
	const contacts = useReactiveValue(contactsStore.profilesForUnblockedContacts);
	const resolvedContacts = $derived($contacts ?? []);

	let currentPage: 'members' | 'group-info' = $state('members');
	let selectedContacts = $state<VerifyingKey[]>([]);
	let groupName = $state('');
	let groupImage = $state<string | undefined>(undefined);
	let creating = $state(false);

	async function createGroupChat() {
		creating = true;
		try {
			const groupStore = await chatsStore.createGroup(
				Array.from(selectedContacts),
			);
			await setInfo.mutateAsync({
				chatId: groupStore.chatId,
				info: {
					name: groupName.trim(),
					description: null,
					image: groupImage ?? null,
				},
			});
			await goto(`/group-chat/${groupStore.chatId}`);
		} finally {
			creating = false;
		}
	}
</script>

{#if currentPage === 'members'}
	<MembersStep
		bind:selectedContacts
		onNext={() => (currentPage = 'group-info')}
	/>
{:else if currentPage === 'group-info'}
	<GroupInfoStep
		bind:groupName
		bind:groupImage
		{selectedContacts}
		{resolvedContacts}
		{creating}
		onBack={() => (currentPage = 'members')}
		onCreate={createGroupChat}
	/>
{/if}
