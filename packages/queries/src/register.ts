declare module '@tanstack/svelte-query' {
	interface Register {
		queryKey: readonly [
			(
				| 'me'
				| 'agents'
				| 'profiles'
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
