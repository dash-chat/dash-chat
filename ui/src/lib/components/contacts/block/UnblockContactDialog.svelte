<script lang="ts">
	import { m } from '$lib/paraglide/messages.js';
	import { createMutation, useQueryClient } from '@tanstack/svelte-query';
	import { unblockContactMutation } from 'dash-chat-queries';
	import type { AgentId } from 'dash-chat-stores';
	import ActionDialog from '$lib/components/navigation/ActionDialog.svelte';
	import { showToast } from '$lib/utils/toasts';

	let {
		opened = $bindable(),
		agentId,
		name,
	}: {
		opened: boolean;
		agentId: AgentId;
		name: string;
	} = $props();

	const queryClient = useQueryClient();
	const unblock = createMutation(() => unblockContactMutation(queryClient));

	async function confirm() {
		try {
			await unblock.mutateAsync(agentId);
			// Closing can unmount whatever owns `name`, so resolve the toast first.
			const toast = m.contactUnblockedToast({ name });
			opened = false;
			showToast(toast);
			return { success: true as const };
		} catch (e) {
			console.error(e);
			return { success: false as const, error: m.errorUnexpected(), cause: e };
		}
	}
</script>

<ActionDialog
	{opened}
	onCancel={() => (opened = false)}
	title={m.unblockContactTitle({ name })}
	description={m.unblockContactDescription()}
	actions={[
		{
			text: m.unblock(),
			testid: 'unblock-contact-confirm',
			onClick: confirm,
		},
	]}
/>
