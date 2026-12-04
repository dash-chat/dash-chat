import type {
	AllMailboxesConnectionState,
	MailboxConnectionHealth,
} from 'dash-chat-stores';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
	connectionModes,
	connectionStatus,
	isAloneOnWifi,
	isOnWifi,
	peersConnectedOverP2p,
} from './connection-status';

const RESUMED_AT = Date.parse('2026-01-05T12:00:00Z');
const BEFORE_RESUME = '2026-01-05T11:59:00Z';
const AFTER_RESUME = '2026-01-05T12:00:01Z';
const SETTLED_AT = RESUMED_AT + 10_000;

function answering(at: string | null = AFTER_RESUME): MailboxConnectionHealth {
	return {
		status: 'Active',
		consecutive_errors: 0,
		next_poll_in_ms: 0,
		last_success_at: at,
		last_error: null,
	};
}

function failing(
	consecutiveErrors: number,
	at: string = AFTER_RESUME,
): MailboxConnectionHealth {
	return {
		status: 'Active',
		consecutive_errors: consecutiveErrors,
		next_poll_in_ms: 0,
		last_success_at: BEFORE_RESUME,
		last_error: { at, message: 'timed out' },
	};
}

function status(
	mailboxes: Partial<AllMailboxesConnectionState>,
	peerOnline = false,
) {
	return connectionStatus(
		{ cloudMailbox: null, localMailboxes: [], ...mailboxes },
		peerOnline,
		RESUMED_AT,
	);
}

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(RESUMED_AT + 1_000);
});

afterEach(() => {
	vi.useRealTimers();
});

describe('connectionStatus', () => {
	it('reads cloud once the cloud answered since the resume', () => {
		expect(status({ cloudMailbox: answering() })).toEqual({
			status: 'cloud',
			hasAnotherRoute: false,
		});
	});

	it('reads cloud with another route while a hub is reachable too', () => {
		expect(
			status({ cloudMailbox: answering(), localMailboxes: [answering()] }),
		).toEqual({ status: 'cloud', hasAnotherRoute: true });
	});

	it('reads cloud with another route while a peer is online too', () => {
		expect(status({ cloudMailbox: answering() }, true)).toEqual({
			status: 'cloud',
			hasAnotherRoute: true,
		});
	});

	it('reads local with another route while a peer is online too', () => {
		expect(
			status({ cloudMailbox: failing(2), localMailboxes: [answering()] }, true),
		).toEqual({ status: 'local', count: 1, hasAnotherRoute: true });
	});

	it('reads pending while the cloud has only answered before the resume', () => {
		expect(status({ cloudMailbox: answering(BEFORE_RESUME) })).toEqual({
			status: 'pending',
		});
	});

	it('reads pending while a just-registered cloud has not answered yet', () => {
		expect(status({ cloudMailbox: answering(null) })).toEqual({
			status: 'pending',
		});
	});

	it('reads pending, not local, when the cloud failed a single poll', () => {
		expect(
			status({ cloudMailbox: failing(1), localMailboxes: [answering()] }),
		).toEqual({ status: 'pending' });
	});

	it('reads local with the reachable hub count once the cloud is down', () => {
		expect(
			status({
				cloudMailbox: failing(2),
				localMailboxes: [answering(), failing(3)],
			}),
		).toEqual({ status: 'local', count: 1, hasAnotherRoute: false });
	});

	it('reads disconnected as soon as the cloud failed since the resume', () => {
		expect(status({ cloudMailbox: failing(2) })).toEqual({
			status: 'disconnected',
		});
	});

	it('reads p2p instead of disconnected while a peer is online', () => {
		expect(status({ cloudMailbox: failing(2) }, true)).toEqual({
			status: 'p2p',
		});
	});

	it('reads pending while settling on a failure from before the resume', () => {
		expect(status({ cloudMailbox: failing(2, BEFORE_RESUME) })).toEqual({
			status: 'pending',
		});
	});

	it('reads pending while settling on a cloud that never registered', () => {
		expect(status({})).toEqual({ status: 'pending' });
	});

	it('reads disconnected once settling ends without a verdict', () => {
		vi.setSystemTime(SETTLED_AT);
		expect(status({})).toEqual({ status: 'disconnected' });
	});
});

describe('peersConnectedOverP2p', () => {
	it('names the online peers once nothing else is reachable', () => {
		vi.setSystemTime(SETTLED_AT);
		expect(
			peersConnectedOverP2p(
				{ cloudMailbox: null, localMailboxes: [] },
				['alice'],
				RESUMED_AT,
			),
		).toEqual(['alice']);
	});

	it('names nobody while the cloud answers', () => {
		expect(
			peersConnectedOverP2p(
				{ cloudMailbox: answering(), localMailboxes: [] },
				['alice'],
				RESUMED_AT,
			),
		).toEqual([]);
	});
});

describe('connectionModes', () => {
	function modes(
		mailboxes: Partial<AllMailboxesConnectionState>,
		onlinePeersCount = 0,
	) {
		return connectionModes(
			{ cloudMailbox: null, localMailboxes: [], ...mailboxes },
			onlinePeersCount,
			RESUMED_AT,
		);
	}

	it('judges every mode on its own', () => {
		expect(
			modes(
				{
					cloudMailbox: answering(),
					localMailboxes: [answering(), failing(1), failing(2)],
				},
				3,
			),
		).toEqual({
			internet: 'connected',
			reachableLocalHubsCount: 2,
			onlinePeersCount: 3,
		});
	});

	it('reads the internet as pending until the cloud is confirmed', () => {
		expect(modes({ cloudMailbox: answering(BEFORE_RESUME) }).internet).toBe(
			'pending',
		);
	});

	it('reads the internet as disconnected with a hub standing in', () => {
		expect(
			modes({ cloudMailbox: failing(2), localMailboxes: [answering()] }),
		).toEqual({
			internet: 'disconnected',
			reachableLocalHubsCount: 1,
			onlinePeersCount: 0,
		});
	});

	it('reads the internet as pending while settling, then disconnected', () => {
		expect(modes({}).internet).toBe('pending');
		vi.setSystemTime(SETTLED_AT);
		expect(modes({}).internet).toBe('disconnected');
	});
});

const NO_WIFI_NETWORK = { ssid: '', address: '', prefixLength: 0 };
const WIFI_NETWORK = { ssid: '', address: '192.168.1.20', prefixLength: 24 };

describe('isOnWifi', () => {
	it('is a Wi-Fi network with an address', () => {
		expect(isOnWifi(WIFI_NETWORK)).toBe(true);
	});

	it('is not the absence of a Wi-Fi network', () => {
		expect(isOnWifi(NO_WIFI_NETWORK)).toBe(false);
	});

	it('is not a Wi-Fi network that is still unknown', () => {
		expect(isOnWifi(undefined)).toBe(false);
	});
});

describe('isAloneOnWifi', () => {
	it('is reaching nobody on a Wi-Fi network', () => {
		expect(isAloneOnWifi(true, WIFI_NETWORK, false)).toBe(true);
	});

	it('is not reaching nobody without a Wi-Fi network', () => {
		expect(isAloneOnWifi(true, NO_WIFI_NETWORK, false)).toBe(false);
	});

	it('is not a Wi-Fi network somebody is reached through', () => {
		expect(isAloneOnWifi(false, WIFI_NETWORK, false)).toBe(false);
	});

	it('leaves a Wi-Fi network the app is blocked from to the blocked rows', () => {
		expect(isAloneOnWifi(true, WIFI_NETWORK, true)).toBe(false);
	});
});
