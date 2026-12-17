import { type ReactivePromise, reactive, relay } from 'signalium';

import type { LogsClient } from './logs-client';
import type { SimplifiedOperation } from './simplified-types';
import type { TopicId, VerifyingKey } from './types';

export class LogsStore<PAYLOAD> {
	constructor(public logsClient: LogsClient<PAYLOAD>) {}

	authorsForTopic = reactive(
		(topicId: TopicId): ReactivePromise<VerifyingKey[]> =>
			relay<VerifyingKey[]>(state => {
				const fetchAuthors = async () => {
					try {
						const authors = await this.logsClient.getAuthorsForTopic(topicId);
						const current = state.value;
						// An author an event added while this was in flight stays.
						const known = [...(current || [])];
						for (const author of authors) {
							if (!known.includes(author)) known.push(author);
						}

						if (!current || current.length !== known.length) {
							state.value = known;
						}
						return authors;
					} catch (error) {
						state.setError(error);
					}
				};
				fetchAuthors();

				const unsubs = this.logsClient.onNewOperation(
					(operationTopicId, operation) => {
						if (topicId !== operationTopicId) return;
						const authors = state.value || [];
						const author = operation.header.verifying_key;
						if (authors.includes(author)) return;
						state.value = [...(state.value || []), author];
					},
				);

				return () => unsubs();
			}),
	);

	logs = reactive(
		(
			topicId: TopicId,
			author: VerifyingKey,
		): ReactivePromise<SimplifiedOperation<PAYLOAD>[]> =>
			relay<SimplifiedOperation<PAYLOAD>[]>(state => {
				const fetchLog = async () => {
					try {
						const log = await this.logsClient.getLog(topicId, author);
						const merged = withOpsMissingFrom(log, state.value ?? []);
						// Logs are append-only per author; same length means same content.
						if (!(state.value && state.value.length === merged.length)) {
							state.value = merged;
						}
						return log;
					} catch (error) {
						state.setError(error);
					}
				};
				fetchLog();

				const unsubs = this.logsClient.onNewOperation(
					(operationTopicId, operation) => {
						if (topicId !== operationTopicId) return;
						if (author !== operation.header.verifying_key) return;

						// A topic's notifications also carry operations of other logs
						// (a direct chat's preaccept logs), whose seq numbers are not
						// this log's. With nothing to compare against, ask the backend.
						const held = state.value ?? [];
						const known = held[0];
						if (known === undefined) {
							fetchLog();
							return;
						}
						if (known.header.log_id !== operation.header.log_id) return;

						// We already have this operation
						if (held.find(op => op.header.seq_num === operation.header.seq_num))
							return;

						state.value = [...held, operation];

						// An operation before this one never reached us as an event.
						const last = held[held.length - 1];
						if (operation.header.seq_num > last.header.seq_num + 1) fetchLog();
					},
				);
				return () => unsubs();
			}),
	);

	logsForAllAuthors = reactive(async (topicId: TopicId) => {
		const authorsForTopic = await this.authorsForTopic(topicId);

		const logs = await Promise.all(
			authorsForTopic.map(author => this.logs(topicId, author)),
		);

		const logsForAllAuthors: Record<
			VerifyingKey,
			SimplifiedOperation<PAYLOAD>[]
		> = {};
		for (let i = 0; i < authorsForTopic.length; i++) {
			logsForAllAuthors[authorsForTopic[i]] = logs[i];
		}

		return logsForAllAuthors;
	});
}

/** `fetched` and the operations of `held` it lacks: the ones an event appended
 * after the backend read the log, which a response arriving later must not
 * drop. `held` gives way when it is of another log. */
function withOpsMissingFrom<PAYLOAD>(
	fetched: SimplifiedOperation<PAYLOAD>[],
	held: SimplifiedOperation<PAYLOAD>[],
): SimplifiedOperation<PAYLOAD>[] {
	if (fetched.length === 0) return held;
	const logId = fetched[0].header.log_id;
	const fetchedSeqNums = new Set(fetched.map(op => op.header.seq_num));
	const missing = held.filter(
		op => op.header.log_id === logId && !fetchedSeqNums.has(op.header.seq_num),
	);
	if (missing.length === 0) return fetched;
	return [...fetched, ...missing].sort(
		(a, b) => a.header.seq_num - b.header.seq_num,
	);
}
