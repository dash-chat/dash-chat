import { type ReactivePromise, reactive, relay } from 'signalium';

import type { IMailboxTrackerStore } from '../mailbox-tracker/mailbox-tracker-store';
import type { DeviceId, LogId, TopicId } from '../p2panda/types';
import { MessageAcks, MessageDeliveryStatus } from '../types';
import type { IMessageAckClient } from './message-ack-client';

export class MessageAckStore {
	constructor(
		public client: IMessageAckClient,
		protected mailboxTracker: IMailboxTrackerStore,
	) {}

	/** Per author of `topic`, the highest operation acked by a device of
	 * another agent. A message is "delivered" when its seq is covered by the
	 * entry for its author. */
	acks = reactive(
		(topic: TopicId): ReactivePromise<MessageAcks> =>
			relay(state => {
				const fetchAcks = async () => {
					const acks = await this.client.getMessageAcks(topic);
					// Merge keeping the highest seq per author: an incremental
					// event can land before an older in-flight fetch resolves, and
					// a wholesale replace would let the stale result win.
					state.value = mergeAcks(state.value, acks);
				};

				fetchAcks();

				const unsub = this.client.onNewMessageAcks(topic, acks => {
					state.value = mergeAcks(state.value, acks);
				});

				return () => unsub();
			}),
	);

	/** The delivery status of the operation at `seq` of the author's chat log
	 * in `topic`: "delivered" once acked by a device of another agent, otherwise
	 * "mailbox" once any mailbox holds it, otherwise "sending". */
	deliveryStatus = reactive(
		async (
			topic: TopicId,
			author: DeviceId,
			logId: LogId,
			seq: number,
		): Promise<MessageDeliveryStatus> => {
			const acks = await this.acks(topic);
			const acked = acks[author];
			if (acked !== undefined && acked.seq >= seq) return 'delivered';
			return await this.mailboxStatus(topic, author, logId, seq);
		},
	);

	/** The delivery status of the operation at `seq` of the author's preaccept
	 * log. It only shows whether it was delivered to a mailbox or not. It only
	 * counts as delivered once the contact request is accepted, which also
	 * keeps a pending request from revealing that the peer received it. */
	preacceptDeliveryStatus = reactive(
		async (
			author: DeviceId,
			logId: LogId,
			seq: number,
			accepted: boolean,
		): Promise<MessageDeliveryStatus> => {
			if (accepted) return 'delivered';
			const topic = await this.mailboxTracker.topicOfLog(author, logId);
			if (topic === undefined) return 'sending';
			return await this.mailboxStatus(topic, author, logId, seq);
		},
	);

	/** Whether any mailbox holds the operation yet. A `reactive`, so that the
	 * tracker's subscriptions are awaited while tracked. */
	private mailboxStatus = reactive(
		async (
			topic: TopicId,
			author: DeviceId,
			logId: LogId,
			seq: number,
		): Promise<MessageDeliveryStatus> => {
			const sync = await this.mailboxTracker.syncStatusForOp(
				topic,
				author,
				logId,
				seq,
			);
			return sync.syncedWithCloudMailbox || sync.syncedWithAnyLocalMailbox
				? 'mailbox'
				: 'sending';
		},
	);
}

function mergeAcks(
	current: MessageAcks | undefined,
	incoming: MessageAcks,
): MessageAcks {
	const merged: MessageAcks = { ...(current || {}) };
	for (const [author, acked] of Object.entries(incoming)) {
		const existing = merged[author];
		if (existing === undefined || acked.seq > existing.seq) {
			merged[author] = acked;
		}
	}
	return merged;
}
