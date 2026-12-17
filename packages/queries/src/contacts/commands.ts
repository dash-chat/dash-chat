import type { AgentId } from 'dash-chat-types';

import { invokeAfterSetup } from '../invoke-after-setup';

export function blockContact(agentId: AgentId): Promise<void> {
	return invokeAfterSetup('block_contact', { agentId });
}

export function unblockContact(agentId: AgentId): Promise<void> {
	return invokeAfterSetup('unblock_contact', { agentId });
}

export function reportContact(agentId: AgentId): Promise<void> {
	return invokeAfterSetup('report_contact', { agentId });
}
