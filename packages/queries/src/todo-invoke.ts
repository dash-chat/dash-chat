/** The query function of a query whose backend read isn't written yet. */
export function todoInvoke<T>(): () => Promise<T> {
	return () =>
		Promise.reject(new Error('todoInvoke: backend read not written yet'));
}
