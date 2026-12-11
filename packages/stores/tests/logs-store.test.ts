import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { watcher } from 'signalium';

import type { LogsClient } from '../src/p2panda/logs-client';
import { LogsStore } from '../src/p2panda/logs-store';
import type { SimplifiedOperation } from '../src/p2panda/simplified-types';
import type { TopicId, VerifyingKey } from '../src/p2panda/types';

const TOPIC: TopicId = 'topic';
const ALICE: VerifyingKey = 'alice';

function op(seqNum: number): SimplifiedOperation<string> {
	return {
		hash: `op-${seqNum}`,
		header: {
			verifying_key: ALICE,
			timestamp: seqNum,
			seq_num: seqNum,
			backlink: undefined,
			previous: [],
			topic_id: TOPIC,
			log_id: 'log',
		},
		body: `body-${seqNum}`,
	};
}

type Log = SimplifiedOperation<string>[];

/** A backend whose `getLog` answers only when the test resolves it, so a
 * response can be made to land after the events that followed its read. */
class ManualLogsClient implements LogsClient<string> {
	pendingLogs: Array<(log: Log) => void> = [];
	private handlers = new Set<
		(topicId: TopicId, operation: SimplifiedOperation<string>) => void
	>();

	async getAuthorsForTopic(): Promise<VerifyingKey[]> {
		return [ALICE];
	}

	getLog(): Promise<Log> {
		return new Promise(resolve => this.pendingLogs.push(resolve));
	}

	onNewOperation(
		handler: (topicId: TopicId, operation: SimplifiedOperation<string>) => void,
	) {
		this.handlers.add(handler);
		return () => {
			this.handlers.delete(handler);
		};
	}

	emit(operation: SimplifiedOperation<string>) {
		for (const handler of this.handlers) handler(TOPIC, operation);
	}
}

const settle = () => new Promise(resolve => setTimeout(resolve, 0));

function watchSeqNums(store: LogsStore<string>): () => number[] | undefined {
	const w = watcher(() => {
		const log = store.logs(TOPIC, ALICE);
		return log.isReady ? log.value.map(o => o.header.seq_num) : undefined;
	});
	w.addListener(() => {});
	return () => w.value;
}

describe('LogsStore.logs', () => {
	it('keeps the operations of a later read when an earlier one answers after it', async () => {
		const client = new ManualLogsClient();
		const seqNums = watchSeqNums(new LogsStore(client));
		await settle();

		// With nothing held yet, the event makes the store read the log again.
		client.emit(op(2));
		await settle();
		const [first, second] = client.pendingLogs;
		second([op(0), op(1), op(2)]);
		await settle();
		first([op(0), op(1)]);
		await settle();

		assert.deepEqual(seqNums(), [0, 1, 2]);
	});

	it('reads the log again when an event skips an operation', async () => {
		const client = new ManualLogsClient();
		const seqNums = watchSeqNums(new LogsStore(client));
		await settle();
		client.pendingLogs.shift()!([op(0)]);
		await settle();

		client.emit(op(2));
		await settle();
		assert.equal(client.pendingLogs.length, 1);
		client.pendingLogs.shift()!([op(0), op(1), op(2)]);
		await settle();

		assert.deepEqual(seqNums(), [0, 1, 2]);
	});
});
