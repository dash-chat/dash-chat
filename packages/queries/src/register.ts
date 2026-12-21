declare module '@tanstack/svelte-query' {
	interface Register {
		queryKey: readonly [
			(
				| 'me'
				| 'agents'
				| 'contacts'
				| 'contactRequests'
				| 'settings'
				| 'directChats'
				| 'groupChats'
			),
			...ReadonlyArray<unknown>,
		];
	}
}

export {};
