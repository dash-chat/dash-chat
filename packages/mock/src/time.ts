export function minutesAgo(minutes: number): number {
	return Date.now() - minutes * 60_000;
}
