import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import {
	logsToMessages,
	opsInCausalOrder,
	withPreacceptOps,
} from '../src/chats/messages-store';
import {
	HASH_FN_CONTENT_V1,
	type OpReference,
	type SimplifiedOperation,
} from '../src/p2panda/simplified-types';
import type { DeviceId, Hash } from '../src/p2panda/types';
import { type ChatPayload, type Payload, hasBody } from '../src/types';

const FAST_CLOCK: DeviceId = 'fast-clock';
const SLOW_CLOCK: DeviceId = 'slow-clock';
const BASE_TS = new Date(2026, 0, 5, 12, 0, 0).valueOf();
const DEVICE_AGENTS = {
	[FAST_CLOCK]: 'fast-agent',
	[SLOW_CLOCK]: 'slow-agent',
};
const DEVICE_NAMES = { [FAST_CLOCK]: 'Fast', [SLOW_CLOCK]: 'Slow' };

function mockOpReference(hash: Hash): OpReference {
	return {
		hash_fn: HASH_FN_CONTENT_V1,
		digest: Array.from(hash, c => c.charCodeAt(0)),
	};
}

function chatOp(
	hash: Hash,
	author: DeviceId,
	timestamp: number,
	payload: ChatPayload,
): SimplifiedOperation<Payload> {
	return {
		hash,
		header: {
			verifying_key: author,
			timestamp,
			seq_num: 0,
			backlink: undefined,
			previous: [],
			topic_id: 'topic',
		},
		body: { type: 'Chat', payload },
		reference: mockOpReference(hash),
	};
}

function message(
	hash: Hash,
	author: DeviceId,
	timestamp: number,
	lamport: number,
	reply?: Hash,
): SimplifiedOperation<Payload> {
	return chatOp(hash, author, timestamp, {
		type: 'Message',
		payload: {
			message: `text of ${hash}`,
			media: null,
			reply: reply ? mockOpReference(reply) : undefined,
			lamport,
		},
	});
}

describe('logsToMessages under clock skew', () => {
	it('keeps the quote of a reply stamped before its target', () => {
		const messages = logsToMessages(
			opsInCausalOrder([
				message('reply', SLOW_CLOCK, BASE_TS, 2, 'target'),
				message('target', FAST_CLOCK, BASE_TS + 500, 1),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		assert.deepEqual(messages.reply.replyQuote, {
			kind: 'content',
			author: FAST_CLOCK,
			authorName: 'Fast',
			text: 'text of target',
			media: null,
			scrollTarget: 'target',
		});
	});

	it('keeps a reaction stamped before its target', () => {
		const messages = logsToMessages(
			opsInCausalOrder([
				chatOp('reaction', SLOW_CLOCK, BASE_TS, {
					type: 'Reaction',
					payload: { emoji: '👍', target: mockOpReference('target') },
				}),
				message('target', FAST_CLOCK, BASE_TS + 500, 1),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		const { content } = messages.target;
		assert.ok(hasBody(content));
		assert.deepEqual(content.reactions, { 'slow-agent': '👍' });
	});

	it('freezes the quote at the text the target had when replying', () => {
		const messages = logsToMessages(
			opsInCausalOrder([
				message('target', FAST_CLOCK, BASE_TS, 1),
				message('reply', SLOW_CLOCK, BASE_TS + 100, 2, 'target'),
				chatOp('edit', FAST_CLOCK, BASE_TS + 200, {
					type: 'EditMessage',
					payload: { message: 'edited', target: mockOpReference('target') },
				}),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		const { replyQuote } = messages.reply;
		assert.equal(replyQuote?.kind, 'content');
		assert.equal(replyQuote?.text, 'text of target');
	});
});

function atSeqNum(
	op: SimplifiedOperation<Payload>,
	seqNum: number,
): SimplifiedOperation<Payload> {
	return { ...op, header: { ...op.header, seq_num: seqNum } };
}

describe('logsToMessages with an operation published repeatedly', () => {
	function copyOf(
		reference: Hash,
		hash: Hash,
		seqNum: number,
	): SimplifiedOperation<Payload> {
		const op = atSeqNum(message(hash, FAST_CLOCK, BASE_TS, 1), seqNum);
		return { ...op, reference: mockOpReference(reference) };
	}

	function reactionTo(reference: Hash): SimplifiedOperation<Payload> {
		return chatOp('reaction', SLOW_CLOCK, BASE_TS + 100, {
			type: 'Reaction',
			payload: { emoji: '👍', target: mockOpReference(reference) },
		});
	}

	function reactedHashes(ops: SimplifiedOperation<Payload>[]): Hash[] {
		const messages = logsToMessages(
			opsInCausalOrder(ops),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);
		return Object.values(messages)
			.filter(
				({ content }) =>
					hasBody(content) && Object.keys(content.reactions).length > 0,
			)
			.map(({ hash }) => hash);
	}

	it('resolves a reference to the copy with the lowest sequence number', () => {
		const reacted = reactedHashes([
			copyOf('shared', 'a-republished', 4),
			copyOf('shared', 'z-original', 1),
			reactionTo('shared'),
		]);

		assert.deepEqual(reacted, ['z-original']);
	});

	it('resolves copies sharing a sequence number to the lowest hash', () => {
		const reacted = reactedHashes([
			copyOf('shared', 'copy-b', 2),
			copyOf('shared', 'copy-a', 2),
			reactionTo('shared'),
		]);

		assert.deepEqual(reacted, ['copy-a']);
	});
});

describe('logsToMessages with a reference that names no operation', () => {
	function withStray(payload: ChatPayload): ReturnType<typeof logsToMessages> {
		return logsToMessages(
			opsInCausalOrder([
				message('target', FAST_CLOCK, BASE_TS, 1),
				chatOp('stray', FAST_CLOCK, BASE_TS + 100, payload),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);
	}

	it('ignores the edit', () => {
		const messages = withStray({
			type: 'EditMessage',
			payload: { message: 'edited', target: mockOpReference('unknown') },
		});

		const { content } = messages.target;
		assert.ok(hasBody(content));
		assert.deepEqual(content.editHistory, []);
	});

	it('ignores the delete', () => {
		const messages = withStray({
			type: 'DeleteMessage',
			payload: { targets: [mockOpReference('unknown')] },
		});

		assert.ok(hasBody(messages.target.content));
	});

	it('shows the reply without a quote', () => {
		const messages = withStray({
			type: 'Message',
			payload: {
				message: 'reply',
				media: null,
				reply: mockOpReference('unknown'),
				lamport: 2,
			},
		});

		assert.equal(messages.stray.replyQuote, undefined);
		assert.ok(hasBody(messages.target.content));
	});
});

describe('logsToMessages with operations that do not decrypt', () => {
	function undecryptable(
		hash: Hash,
		seqNum: number,
	): SimplifiedOperation<Payload> {
		const op = message(hash, FAST_CLOCK, BASE_TS + seqNum, 0);
		return { ...atSeqNum(op, seqNum), body: undefined, undecryptable: true };
	}

	it('shows a placeholder in place of the message', () => {
		const messages = logsToMessages(
			opsInCausalOrder([
				atSeqNum(message('readable', FAST_CLOCK, BASE_TS, 1), 0),
				undecryptable('corrupt', 1),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		assert.equal(messages['corrupt'].content, 'undecryptable');
		assert.ok(hasBody(messages['readable'].content));
	});

	it('shows one placeholder for a run of undecryptable operations', () => {
		const messages = logsToMessages(
			opsInCausalOrder([
				undecryptable('first', 0),
				undecryptable('second', 1),
				undecryptable('third', 2),
			]),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		assert.deepEqual(Object.keys(messages), ['first']);
	});
});

describe('withPreacceptOps', () => {
	it('shows a preaccept message once after it is republished into the chat', () => {
		const preaccept = message('preaccept-copy', FAST_CLOCK, BASE_TS, 1);
		const republished = {
			...message('chat-copy', FAST_CLOCK, BASE_TS, 1),
			reference: preaccept.reference,
		};
		const unrepublished = message('only-preaccept', FAST_CLOCK, BASE_TS, 2);

		const ops = withPreacceptOps([republished], [preaccept, unrepublished]);

		assert.deepEqual(
			ops.map(op => op.hash),
			['chat-copy', 'only-preaccept'],
		);
	});

	it('lets a chat operation target a message that only sits in a preaccept log', () => {
		const preaccept = message('preaccept', FAST_CLOCK, BASE_TS, 1);
		const edit = chatOp('edit', FAST_CLOCK, BASE_TS + 1, {
			type: 'EditMessage',
			payload: { message: 'edited', target: mockOpReference('preaccept') },
		});

		const messages = logsToMessages(
			opsInCausalOrder(withPreacceptOps([edit], [preaccept])),
			{},
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		const content = messages['preaccept'].content;
		assert.ok(hasBody(content));
		assert.equal(content.message, 'edited');
	});

	it('keeps the placeholder of a message deleted before the chat was accepted', () => {
		const deleted = {
			...message('preaccept', FAST_CLOCK, BASE_TS, 1),
			body: undefined,
		};
		const republishedDelete = chatOp('delete', FAST_CLOCK, BASE_TS + 1, {
			type: 'DeleteMessage',
			payload: { targets: [mockOpReference('preaccept')] },
		});

		const messages = logsToMessages(
			opsInCausalOrder(withPreacceptOps([republishedDelete], [deleted])),
			{ preaccept: 'DeletedForEveryone' },
			DEVICE_AGENTS,
			DEVICE_NAMES,
		);

		assert.equal(messages['preaccept'].content, 'deleted-for-everyone');
	});
});
